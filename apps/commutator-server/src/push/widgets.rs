//! Phone Home Screen widgets (Labs) kept current while the app is closed. A
//! machine's engine posts its widget list when an agent changes it; the
//! server keeps the last one in memory and nudges the account's phones,
//! whose widget then fetches the lists itself.
//!
//! - `POST   /widgets [PhoneWidget]` (a machine's bearer): its whole list.
//! - `PUT    /widgets/target {platform, token, environment, key}` (a phone):
//!   where to nudge it (`apns`: WidgetKit's push token; `fcm`: the phone's
//!   FCM token) and `key`, a random secret the phone made for `GET`.
//! - `DELETE /widgets/target`: the phone turned them off.
//! - `GET    /widgets?key=` → `{machineId: [PhoneWidget]}`: every machine's
//!   last list this server has seen. Only a key, never the phone's bearer: a
//!   widget extension holds it, and it opens nothing else.
//!
//! iOS gets `apns-push-type: widgets` (WidgetKit reloads the widget; the push
//! carries nothing); Android an FCM data message `{type: "widgets"}`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;

use crate::{App, Kind, TokenQuery, fail, lock};

pub(crate) const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS widget_targets (
    device_id TEXT PRIMARY KEY,
    platform TEXT NOT NULL,
    token TEXT NOT NULL,
    environment TEXT NOT NULL,
    key TEXT NOT NULL UNIQUE
);";

/// A machine's list as posted (the engine caps it well under this).
const MAX_LIST: usize = 256 * 1024;

/// Every account's widget lists: user → machine → list. In memory: after a
/// restart a machine's list comes back with its next change, and until then
/// phones keep the one they have (a machine missing here isn't "none").
#[derive(Default)]
pub(crate) struct Shelf(Mutex<HashMap<String, HashMap<String, serde_json::Value>>>);

impl Shelf {
    pub(crate) fn forget(&self, user: &str) {
        lock(&self.0).remove(user);
    }

    /// Whether it differs from the last list `machine` posted.
    fn set(&self, user: &str, machine: &str, list: serde_json::Value) -> bool {
        let mut shelf = lock(&self.0);
        let lists = shelf.entry(user.to_owned()).or_default();
        lists.insert(machine.to_owned(), list.clone()) != Some(list)
    }

    fn of(&self, user: &str) -> HashMap<String, serde_json::Value> {
        lock(&self.0).get(user).cloned().unwrap_or_default()
    }
}

#[derive(Deserialize)]
pub(crate) struct Target {
    platform: String,
    token: String,
    #[serde(default)]
    environment: String,
    key: String,
}

#[derive(Deserialize)]
pub(crate) struct KeyQuery {
    key: String,
}

/// A registered phone: (device, platform, token, environment).
type WidgetTarget = (String, String, String, String);

impl App {
    fn widget_targets_of(&self, user: &str) -> rusqlite::Result<Vec<WidgetTarget>> {
        let db = lock(&self.db);
        let mut stmt = db.prepare(
            "SELECT w.device_id, w.platform, w.token, w.environment FROM widget_targets w
             JOIN devices d ON d.id = w.device_id WHERE d.user_id = ?1",
        )?;
        stmt.query_map([user], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))?
            .collect()
    }

    fn remove_widget_target(&self, device: &str) {
        let _ = lock(&self.db).execute("DELETE FROM widget_targets WHERE device_id = ?1", [device]);
    }

    /// The account whose phone made `key`; the join drops signed-out phones.
    fn widget_key_user(&self, key: &str) -> Option<String> {
        lock(&self.db)
            .query_row(
                "SELECT d.user_id FROM widget_targets w JOIN devices d ON d.id = w.device_id WHERE w.key = ?1",
                [key],
                |row| row.get(0),
            )
            .ok()
    }

    /// Nudge `targets`: their widgets fetch the lists again. Best effort.
    fn nudge_widgets(self: &Arc<Self>, targets: Vec<WidgetTarget>) {
        if targets.is_empty() {
            return;
        }
        let app = self.clone();
        tokio::spawn(async move {
            let apns_payload = serde_json::json!({ "aps": { "content-changed": true } });
            let fcm_payload = serde_json::json!({ "type": "widgets" });
            for (device, platform, token, environment) in targets {
                let sent = match (platform.as_str(), &app.push.apns, &app.push.fcm) {
                    ("apns", Some(apns), _) => apns.send_widgets(&token, &environment, &apns_payload).await,
                    ("fcm", _, Some(fcm)) => fcm.send_data(&token, &fcm_payload).await,
                    _ => continue,
                };
                match sent {
                    Ok(true) => {}
                    Ok(false) => app.remove_widget_target(&device),
                    Err(err) => tracing::warn!(%device, error = %err, "widget push failed"),
                }
            }
        });
    }
}

pub(crate) async fn post_widgets(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    Json(list): Json<serde_json::Value>,
) -> Response {
    let device = match app.authenticate(&headers, q.token.as_deref()) {
        Ok(device) => device,
        Err(status) => return status.into_response(),
    };
    if device.kind != Kind::Machine {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !list.is_array() || list.to_string().len() > MAX_LIST {
        return fail(StatusCode::BAD_REQUEST, "not a widget list");
    }
    if app.widgets.set(&device.user, &device.id, list) {
        match app.widget_targets_of(&device.user) {
            Ok(targets) => app.nudge_widgets(targets),
            Err(err) => return fail(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
        }
    }
    StatusCode::ACCEPTED.into_response()
}

pub(crate) async fn get_widgets(State(app): State<Arc<App>>, Query(q): Query<KeyQuery>) -> Response {
    match app.widget_key_user(&q.key) {
        Some(user) => Json(app.widgets.of(&user)).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

pub(crate) async fn put_target(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    Json(target): Json<Target>,
) -> Response {
    let device = match app.authenticate(&headers, q.token.as_deref()) {
        Ok(device) => device,
        Err(status) => return status.into_response(),
    };
    if !valid(&target) {
        return fail(StatusCode::BAD_REQUEST, "not a push token and key");
    }
    let saved = lock(&app.db).execute(
        "INSERT INTO widget_targets (device_id, platform, token, environment, key) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(device_id) DO UPDATE SET platform = excluded.platform,
             token = excluded.token, environment = excluded.environment, key = excluded.key",
        rusqlite::params![device.id, target.platform, target.token, target.environment, target.key],
    );
    match saved {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(err) => fail(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    }
}

pub(crate) async fn delete_target(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    match app.authenticate(&headers, q.token.as_deref()) {
        Ok(device) => {
            app.remove_widget_target(&device.id);
            StatusCode::NO_CONTENT.into_response()
        }
        Err(status) => status.into_response(),
    }
}

/// A push token the senders can use, and a key too long to guess (hex, at
/// least 128 bits).
fn valid(target: &Target) -> bool {
    let token = target.token.as_bytes();
    let key = target.key.as_bytes();
    let key_ok = (32..=128).contains(&key.len()) && key.iter().all(u8::is_ascii_hexdigit);
    let token_ok = match target.platform.as_str() {
        "apns" => {
            !token.is_empty()
                && token.len() <= 400
                && token.iter().all(u8::is_ascii_hexdigit)
                && matches!(target.environment.as_str(), "sandbox" | "production")
        }
        "fcm" => {
            !token.is_empty()
                && token.len() <= 4096
                && token.iter().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':'))
        }
        _ => false,
    };
    key_ok && token_ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_machine_s_list_replaces_its_last_and_only_a_change_nudges() {
        let shelf = Shelf::default();
        let list = serde_json::json!([{ "id": "w1" }]);
        assert!(shelf.set("me", "mac", list.clone()));
        assert!(!shelf.set("me", "mac", list.clone()), "the same list again");
        assert!(shelf.set("me", "linux", serde_json::json!([])));
        let lists = shelf.of("me");
        assert_eq!(lists.len(), 2);
        assert_eq!(lists["mac"], list);
        shelf.forget("me");
        assert!(shelf.of("me").is_empty());
    }

    #[test]
    fn a_key_must_be_long_hex() {
        let target = |key: &str| Target { platform: "fcm".into(), token: "abc:def".into(), environment: String::new(), key: key.into() };
        assert!(valid(&target(&"a1".repeat(16))));
        assert!(!valid(&target("short")));
        assert!(!valid(&target(&"zz".repeat(16))));
    }
}
