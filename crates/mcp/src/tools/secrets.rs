//! `request_secret`: an agent asks the person for a credential. The person
//! answers on any of their devices, sealed to this chat's host, which keeps
//! the value in an owner-only file; the agent gets the file's path, never
//! the value (a plain, non-secret field comes back as text).

use std::time::{Duration, Instant};

use commutator_proto::SecretField;
use commutator_rpc::{RpcError, methods};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{ToolDef, Tools};

pub(super) const REQUEST_SECRET: &str = "request_secret";
/// Offered to a chat's agent only: the request belongs to its chat.
pub(super) const NAMES: [&str; 1] = [REQUEST_SECRET];

/// The engine's default and ceiling, so the wait ends with the request.
const DEFAULT_TIMEOUT_SECS: u64 = 600;
const MAX_TIMEOUT_SECS: u64 = 3600;
/// How often a waiting request is looked at again.
const POLL: Duration = Duration::from_secs(1);
/// Grace past the request's own timeout, for the engine to settle it.
const GRACE_SECS: u64 = 5;
/// The engine's refusal for a request it doesn't hold.
const UNKNOWN_REQUEST: &str = "No such secret request";

pub(super) fn catalog() -> Vec<ToolDef> {
    vec![ToolDef {
        name: REQUEST_SECRET,
        description: concat!(
            "Ask the person for a credential (an API key, a token, a password) instead of having them paste it into the chat. ",
            "They answer in Commutator on any of their devices; the value never passes through the model or the relay in the clear. ",
            "Waits for the answer. On `saved` you get the path of an owner-only file per field (`file`, or `files`); a field with `secret: false` comes back as text in `values`. ",
            "Use the file inside the command that needs it, e.g. `\"$(cat <file>)\"`. Never print it, and never put the value in a message, a file in the repo, or a delegated chat's task. ",
            "Ask whenever the person would otherwise have to paste a credential. ",
            "Otherwise `status` is declined, cancelled, timedOut or failed, with a `note`."
        ),
        input_schema: json!({
            "type": "object",
            "properties": {
                "label": { "type": "string", "description": "What is asked for, e.g. \"Stripe API key\"." },
                "reason": { "type": "string", "description": "Why you need it, in a sentence, shown to the person." },
                "url": { "type": "string", "description": "An https page where they can get or make it." },
                "fields": {
                    "type": "array",
                    "description": "Several values to ask for at once (default: one secret field named `value`).",
                    "items": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string", "description": "A short name for the file or key, e.g. client_id." },
                            "label": { "type": "string", "description": "Shown to the person." },
                            "secret": { "type": "boolean", "description": "Masked and kept in a file (default true); false comes back as text." }
                        },
                        "required": ["name", "label"]
                    }
                },
                "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 3600, "description": "How long to wait for the person (default 600)." }
            },
            "required": ["label", "reason"]
        }),
    }]
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestArgs {
    label: String,
    reason: String,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    fields: Vec<SecretField>,
    #[serde(default)]
    timeout_secs: Option<u64>,
}

/// What the agent sees for the engine's `report` of a request that asked
/// for `fields` (none: one secret field named `value`).
fn shape(report: Value, fields: &[SecretField]) -> Value {
    let status = report["status"].as_str().unwrap_or("failed").to_owned();
    if status != "saved" {
        let note = match status.as_str() {
            "declined" => "The person declined",
            "failed" => "The answer couldn't be opened; ask again",
            "pending" => "Still waiting for the person",
            _ => "Not answered",
        };
        return json!({ "status": status, "note": note });
    }
    let files = report["files"].clone();
    let values = report["values"].as_object().filter(|v| !v.is_empty());
    let lone_secret = match fields {
        [] => true,
        [one] => one.secret,
        _ => false,
    };
    let mut out = Map::new();
    out.insert("status".into(), json!(status));
    if lone_secret && values.is_none() {
        // The one field's name is `value` unless the agent named it.
        let name = fields.first().map_or("value", |f| f.name.as_str());
        let file = files
            .get(name)
            .or_else(|| files.as_object().and_then(|f| f.values().next()));
        out.insert("file".into(), file.cloned().unwrap_or(Value::Null));
    } else {
        // Only plain fields: no files to name.
        if files.as_object().is_some_and(|f| !f.is_empty()) {
            out.insert("files".into(), files);
        }
        if let Some(values) = values {
            out.insert("values".into(), Value::Object(values.clone()));
        }
    }
    Value::Object(out)
}

/// What the agent sees for one poll of the request. One the engine no
/// longer knows (it restarted mid-wait) was never answered.
fn polled(report: Result<Value, RpcError>, fields: &[SecretField]) -> Result<Value, String> {
    let report = match report {
        Err(error) if error.to_string().contains(UNKNOWN_REQUEST) => {
            json!({ "status": "cancelled" })
        }
        report => report.map_err(plain)?,
    };
    Ok(shape(report, fields))
}

fn plain(error: RpcError) -> String {
    match error {
        RpcError::Failed(message) => message,
        RpcError::UnknownMethod(_) => {
            "This Commutator can't ask for secrets yet; update Commutator to use it.".into()
        }
        other => other.to_string(),
    }
}

impl Tools {
    #[inline(never)]
    pub(super) fn secrets_boxed<'a>(
        &'a self,
        _tool: &'a str,
        args: Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, String>> + Send + 'a>>
    {
        Box::pin(async move {
            let args = if args.is_null() { json!({}) } else { args };
            let args: RequestArgs =
                serde_json::from_value(args).map_err(|e| format!("invalid arguments: {e}"))?;
            self.request_secret(args).await
        })
    }

    async fn request_secret(&self, args: RequestArgs) -> Result<Value, String> {
        let chat_id =
            self.commutator.origin().chat_id.clone().ok_or(
                "only a chat's agent can ask for a secret: the request belongs to its chat",
            )?;
        let wait = args
            .timeout_secs
            .unwrap_or(DEFAULT_TIMEOUT_SECS)
            .clamp(1, MAX_TIMEOUT_SECS)
            + GRACE_SECS;
        let mut params = json!({
            "chatId": chat_id,
            "label": args.label,
            "reason": args.reason,
            "fields": args.fields,
        });
        if let Some(url) = &args.url {
            params["url"] = json!(url);
        }
        if let Some(secs) = args.timeout_secs {
            params["timeoutSecs"] = json!(secs);
        }
        let started = self
            .commutator
            .call_rpc(methods::REQUEST_SECRET, params)
            .await
            .map_err(plain)?;
        let id = started["id"].as_str().unwrap_or_default().to_owned();
        let until = Instant::now() + Duration::from_secs(wait);
        loop {
            let report = self
                .commutator
                .call_rpc(
                    methods::GET_SECRET_REQUEST,
                    json!({ "chatId": chat_id, "id": id }),
                )
                .await;
            let shown = polled(report, &args.fields)?;
            if shown["status"] != "pending" || Instant::now() >= until {
                return Ok(shown);
            }
            tokio::time::sleep(POLL).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(name: &str, secret: bool) -> SecretField {
        SecretField {
            name: name.into(),
            label: name.into(),
            secret,
        }
    }

    #[test]
    fn catalog_names_match() {
        assert_eq!(catalog().iter().map(|d| d.name).collect::<Vec<_>>(), NAMES);
    }

    #[test]
    fn one_secret_field_reads_as_a_file() {
        let report = json!({ "status": "saved", "files": { "value": "/p" } });
        assert_eq!(
            shape(report.clone(), &[]),
            json!({ "status": "saved", "file": "/p" })
        );
        assert_eq!(
            shape(report, &[field("value", true)]),
            json!({ "status": "saved", "file": "/p" })
        );
    }

    #[test]
    fn plain_fields_come_back_as_values() {
        let report = json!({
            "status": "saved",
            "files": { "key": "/k" },
            "values": { "user": "me" }
        });
        let fields = [field("key", true), field("user", false)];
        assert_eq!(
            shape(report, &fields),
            json!({ "status": "saved", "files": { "key": "/k" }, "values": { "user": "me" } })
        );
    }

    #[test]
    fn only_plain_fields_come_back_without_files() {
        // The engine leaves an empty `files` out.
        let report = json!({ "status": "saved", "values": { "user": "me", "org": "acme" } });
        let fields = [field("user", false), field("org", false)];
        assert_eq!(
            shape(report, &fields),
            json!({ "status": "saved", "values": { "user": "me", "org": "acme" } })
        );
        let report = json!({ "status": "saved", "values": { "user": "me" } });
        assert_eq!(
            shape(report, &[field("user", false)]),
            json!({ "status": "saved", "values": { "user": "me" } })
        );
    }

    /// The engine forgot the request mid-wait (it restarted): not answered.
    #[test]
    fn a_forgotten_request_reads_cancelled() {
        // In process, and as it reads over the wire.
        for error in [
            RpcError::BadParams("No such secret request".into()),
            RpcError::Failed("bad params: No such secret request".into()),
        ] {
            assert_eq!(
                polled(Err(error), &[]),
                Ok(json!({ "status": "cancelled", "note": "Not answered" }))
            );
        }
        assert_eq!(
            polled(Err(RpcError::Failed("boom".into())), &[]),
            Err("boom".to_owned())
        );
        assert_eq!(
            polled(Ok(json!({ "status": "declined" })), &[]),
            Ok(json!({ "status": "declined", "note": "The person declined" }))
        );
    }

    #[test]
    fn other_statuses_carry_a_note() {
        let note = |s: &str| shape(json!({ "status": s }), &[])["note"].clone();
        assert_eq!(note("failed"), "The answer couldn't be opened; ask again");
        assert_eq!(note("cancelled"), "Not answered");
        assert_eq!(note("timedOut"), "Not answered");
        assert!(
            shape(json!({ "status": "declined" }), &[])
                .get("file")
                .is_none()
        );
    }
}
