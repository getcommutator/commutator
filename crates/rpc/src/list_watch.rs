//! The reader's side of a list watch (`WatchChats`, `WatchDevices`,
//! `WatchSessions`) asked for changes only: the whole list once, then the rows
//! that changed. Every reader of those lists folds them here.

use serde_json::Value;

use crate::methods;

/// The key of `method`'s rows, for a watch that can send changes only.
fn row_key(method: &str) -> Option<&'static str> {
    match method {
        methods::WATCH_CHATS | methods::WATCH_DEVICES => Some("id"),
        methods::WATCH_SESSIONS => Some("chatId"),
        _ => None,
    }
}

/// What a watch has sent so far. A watch without rows to key, and an engine
/// that doesn't know `changes`, send the whole of it every time, which works
/// the same.
pub struct ListWatch {
    key: Option<&'static str>,
    held: Value,
}

impl ListWatch {
    pub fn new(method: &str) -> Self {
        Self { key: row_key(method), held: Value::Null }
    }

    /// The watch's params: `params`, asking for changes where they're served.
    pub fn params(&self, mut params: Value) -> Value {
        if self.key.is_some() {
            params["changes"] = true.into();
        }
        params
    }

    /// Take one frame in: the whole value as it is now. A new subscription
    /// starts with the whole list, so the same watch goes on across them.
    pub fn take(&mut self, mut frame: Value) -> &Value {
        let (Some(key), true) = (self.key, frame["changed"].is_array()) else {
            self.held = frame;
            return &self.held;
        };
        let Value::Array(changed) = frame["changed"].take() else { unreachable!("checked") };
        let mut rows = match self.held.take() {
            Value::Array(rows) => rows,
            _ => Vec::new(),
        };
        let removed = frame["removed"].as_array().map_or(&[][..], Vec::as_slice);
        rows.retain(|row| !removed.contains(&row[key]));
        for row in changed {
            match rows.iter_mut().find(|held| held[key] == row[key]) {
                Some(held) => *held = row,
                None => rows.push(row),
            }
        }
        if let Some(order) = frame["order"].as_array() {
            let at: std::collections::HashMap<&str, usize> =
                order.iter().enumerate().filter_map(|(at, k)| Some((k.as_str()?, at))).collect();
            rows.sort_by_key(|row| row[key].as_str().and_then(|k| at.get(k)).copied());
        }
        self.held = Value::Array(rows);
        &self.held
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// (Change frames as the engine makes them: its `rpc` tests.)
    #[test]
    fn whole_values_replace_what_was_held() {
        let mut chats = ListWatch::new(methods::WATCH_CHATS);
        chats.take(json!([{ "id": "a" }, { "id": "b" }]));
        // An engine that doesn't know `changes`, or a new subscription.
        assert_eq!(chats.take(json!([{ "id": "c" }])), &json!([{ "id": "c" }]));

        // Not a list of rows: as it came, whatever its fields are called.
        let mut other = ListWatch::new(methods::WATCH_SPACES);
        assert_eq!(other.params(json!({})), json!({}));
        let value = json!({ "changed": [1], "removed": [] });
        assert_eq!(other.take(value.clone()), &value);
    }
}
