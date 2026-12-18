//! Phone Home Screen widgets (Settings → Labs): an agent lays out a widget
//! from a fixed vocabulary, this device's engine keeps it, and the person
//! places it on their iPhone or Android Home Screen from the card it shows
//! in the chat. The phones draw it natively; it never runs code.

use anyhow::Context;
use commutator_rpc::methods;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{ToolDef, Tools};

pub(super) const SET_PHONE_WIDGET: &str = "set_phone_widget";
pub(super) const LIST_PHONE_WIDGETS: &str = "list_phone_widgets";
pub(super) const DELETE_PHONE_WIDGET: &str = "delete_phone_widget";
/// Offered to a chat's agent once Labs turns them on.
pub(super) const NAMES: [&str; 3] = [SET_PHONE_WIDGET, LIST_PHONE_WIDGETS, DELETE_PHONE_WIDGET];

const PLACEMENT: &str = "Saved. The chat shows it with Add to Home Screen; on their phone the person adds Commutator's Agent Widget and picks it by title. It changes only when you set it again (a scheduled task can, on a schedule), and the phone picks that up when the Commutator app syncs.";

pub(super) fn catalog() -> Vec<ToolDef> {
    let tone = json!({ "type": "string", "enum": ["primary", "secondary", "accent", "success", "warning", "danger"] });
    let text = json!({
        "type": "object",
        "properties": {
            "type": { "const": "text" },
            "text": { "type": "string" },
            "style": { "type": "string", "enum": ["title", "body", "caption", "metric"], "description": "metric: a large number or short value. Default body." },
            "tone": tone
        },
        "required": ["type", "text"]
    });
    let gauge = json!({
        "type": "object",
        "properties": {
            "type": { "const": "gauge" },
            "label": { "type": "string" },
            "value": { "type": "number", "minimum": 0, "maximum": 1, "description": "Fill, 0 to 1." },
            "valueText": { "type": "string", "description": "Shown instead of a percent." },
            "tone": tone
        },
        "required": ["type", "label", "value"]
    });
    let list = json!({
        "type": "object",
        "properties": {
            "type": { "const": "list" },
            "items": {
                "type": "array", "minItems": 1, "maxItems": 8,
                "items": {
                    "type": "object",
                    "properties": {
                        "text": { "type": "string" },
                        "detail": { "type": "string" },
                        "done": { "type": "boolean", "description": "Draws a checkbox." }
                    },
                    "required": ["text"]
                }
            },
            "toggleable": { "type": "boolean", "description": "The person checks items with `done` on and off on the phone. Only at the top level, not in a row." }
        },
        "required": ["type", "items"]
    });
    let button = json!({
        "type": "object",
        "properties": {
            "type": { "const": "button" },
            "label": { "type": "string", "description": "At most 40 characters." },
            "action": {
                "description": "url: opens an https link. prompt: sends `text` to this chat as the person's message. runTask: runs a scheduled task (schedule_task's id) on this device now.",
                "anyOf": [
                    { "type": "object", "properties": { "type": { "const": "url" }, "url": { "type": "string", "pattern": "^https://" } }, "required": ["type", "url"] },
                    { "type": "object", "properties": { "type": { "const": "prompt" }, "text": { "type": "string" } }, "required": ["type", "text"] },
                    { "type": "object", "properties": { "type": { "const": "runTask" }, "taskId": { "type": "string" } }, "required": ["type", "taskId"] }
                ]
            },
            "tone": tone
        },
        "required": ["type", "label", "action"]
    });
    let counter = json!({
        "type": "object",
        "description": "A number the person steps with − and + on the phone. Only at the top level, not in a row.",
        "properties": {
            "type": { "const": "counter" },
            "label": { "type": "string", "description": "At most 40 characters." },
            "value": { "type": "integer" },
            "step": { "type": "integer", "description": "Per tap, not 0. Default 1." },
            "tone": tone
        },
        "required": ["type", "label", "value"]
    });
    let row = json!({
        "type": "object",
        "description": "Side by side, equal widths.",
        "properties": {
            "type": { "const": "row" },
            "items": { "type": "array", "minItems": 1, "maxItems": 4, "items": { "anyOf": [text, gauge, button] } }
        },
        "required": ["type", "items"]
    });
    vec![
        ToolDef {
            name: SET_PHONE_WIDGET,
            description: concat!(
                "Make or update a widget the person can put on their phone's Home Screen (iPhone or Android) with the Commutator app. ",
                "Without `id` it makes one; with `id` (from list_phone_widgets) it replaces that one's title and elements. ",
                "Gather the data first: what it shows stays until you set it again, for example from a scheduled task (schedule_task). ",
                "Keep it glanceable: a small widget shows the first few elements, a large one about a dozen lines. ",
                "Tapping it opens this chat. Texts are at most 200 characters, the title 60. ",
                "Buttons, toggleable lists and counters are the person's to tap: their checks and counts reach you in list_phone_widgets ",
                "(once the phone syncs), and a check or count on an element you renamed or moved since is dropped."
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Update this widget instead of making one." },
                    "title": { "type": "string" },
                    "elements": {
                        "type": "array", "minItems": 1, "maxItems": 12,
                        "description": "Top to bottom.",
                        "items": { "anyOf": [text, gauge, list, row, button, counter] }
                    }
                },
                "required": ["title", "elements"]
            }),
        },
        ToolDef {
            name: LIST_PHONE_WIDGETS,
            description: "This device's phone Home Screen widgets, with their ids and content.",
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        ToolDef {
            name: DELETE_PHONE_WIDGET,
            description: "Delete a phone Home Screen widget by id (from list_phone_widgets), only when the person asks.",
            input_schema: json!({
                "type": "object",
                "properties": { "id": { "type": "string" } },
                "required": ["id"]
            }),
        },
    ]
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SetArgs {
    #[serde(default)]
    id: Option<String>,
    title: String,
    elements: Value,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteArgs {
    id: String,
}

impl Tools {
    #[inline(never)]
    pub(super) fn phone_widgets_boxed<'a>(
        &'a self,
        tool: &'a str,
        args: Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, String>> + Send + 'a>>
    {
        Box::pin(async move {
            let args = if args.is_null() { json!({}) } else { args };
            let invalid = |e: serde_json::Error| format!("invalid arguments: {e}");
            let result = match tool {
                SET_PHONE_WIDGET => {
                    self.set_phone_widget(serde_json::from_value(args).map_err(invalid)?).await
                }
                LIST_PHONE_WIDGETS => self
                    .commutator
                    .call(methods::LIST_PHONE_WIDGETS, json!({}))
                    .await
                    .map(|widgets| json!({ "widgets": widgets })),
                _ => {
                    let args: DeleteArgs = serde_json::from_value(args).map_err(invalid)?;
                    self.commutator
                        .call(methods::DELETE_PHONE_WIDGET, json!({ "id": args.id }))
                        .await
                }
            };
            result.map_err(|e| format!("{e:#}"))
        })
    }

    async fn set_phone_widget(&self, args: SetArgs) -> anyhow::Result<Value> {
        let chat_id = self
            .commutator
            .origin()
            .chat_id
            .clone()
            .context("set_phone_widget only works from an agent Commutator launched in a chat")?;
        let widget = self
            .commutator
            .call(
                methods::SET_PHONE_WIDGET,
                json!({ "chatId": chat_id, "id": args.id, "title": args.title, "elements": args.elements }),
            )
            .await?;
        Ok(json!({ "widget": widget, "placement": PLACEMENT }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_names_match() {
        assert_eq!(catalog().iter().map(|d| d.name).collect::<Vec<_>>(), NAMES);
    }
}
