//! The account's other machines in this engine's lists: each machine the
//! account's server lists (`GET /devices`) is asked, over the relay, for its own
//! devices, projects, chats and sessions (`ownOnly` watches), and what it
//! answers is shown to this engine's clients beside its own
//! ([`WorkspaceHost::set_peer`]), never written into its registry. Calls about
//! those rows go to that machine (`rpc.rs`, `peer_target`).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use commutator_proto::{Chat, Device, Session, Space};
use commutator_rpc::{LinkCache, ListWatch, methods};
use serde::Deserialize;

use crate::account::Account;
use crate::workspace_host::WorkspaceHost;

/// How often the account's machines are listed again (one that came online,
/// one that left the account).
const LIST_EVERY: Duration = Duration::from_secs(30);
/// How often a machine whose watches are open is stamped as seen: clients
/// call a device online within 70 s of it.
const SEEN_EVERY: Duration = Duration::from_secs(20);

/// One of the account's devices, as `GET /devices` lists it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerDevice {
    id: String,
    name: String,
    kind: String,
    online: bool,
    /// Epoch seconds.
    last_seen: i64,
    current: bool,
}

/// Mirrors the account's other machines into `workspace` until aborted.
pub fn spawn(workspace: WorkspaceHost, links: Arc<LinkCache>, account: Account) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut mirrors: HashMap<String, tokio::task::JoinHandle<()>> = HashMap::new();
        loop {
            match commutator_account::devices(&account.server_url, &account.token).await {
                Ok(listed) => {
                    let machines: Vec<ServerDevice> = serde_json::from_value::<Vec<ServerDevice>>(listed)
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|d| d.kind == "machine" && !d.current && d.id != account.device_id)
                        .collect();
                    // Machines that left the account leave the lists.
                    mirrors.retain(|id, task| {
                        let kept = machines.iter().any(|m| &m.id == id);
                        if !kept {
                            task.abort();
                            workspace.drop_peer(id);
                        }
                        kept
                    });
                    for machine in &machines {
                        // Selectable before it answers, with what the server knows.
                        let seen = DateTime::from_timestamp(machine.last_seen, 0);
                        workspace.set_peer(&machine.id, |peer| {
                            if peer.device.is_none() {
                                peer.device = Some(placeholder(&machine.id, &machine.name, seen));
                            }
                        });
                        let running = mirrors.get(&machine.id).is_some_and(|task| !task.is_finished());
                        if machine.online && !running {
                            let task = tokio::spawn(mirror(workspace.clone(), links.clone(), machine.id.clone()));
                            mirrors.insert(machine.id.clone(), task);
                        }
                    }
                }
                Err(error) => tracing::debug!(%error, "couldn't list the account's machines"),
            }
            tokio::time::sleep(LIST_EVERY).await;
        }
    })
}

fn placeholder(id: &str, name: &str, last_seen: Option<DateTime<Utc>>) -> Device {
    Device {
        id: id.to_owned(),
        name: name.to_owned(),
        platform: String::new(),
        last_seen_at: last_seen,
        created_at: None,
        version: None,
        cursor_sdk_version: None,
        capabilities: Vec::new(),
    }
}

/// Follows machine `id`'s own rows until a watch ends; its sessions then go
/// (nothing it runs is known), its projects and chats stay, shown as on a
/// machine last seen when the watches ended. The supervisor starts it again
/// while the server lists the machine online.
async fn mirror(workspace: WorkspaceHost, links: Arc<LinkCache>, id: String) {
    if let Err(error) = follow(&workspace, &links, &id).await {
        tracing::info!(device = %id, %error, "stopped mirroring a machine");
    }
    workspace.set_peer(&id, |peer| peer.sessions.clear());
}

async fn follow(workspace: &WorkspaceHost, links: &Arc<LinkCache>, id: &str) -> Result<(), String> {
    let client = links.client(id).await.map_err(|e| e.to_string())?;
    // Only the rows that change, where the machine serves that: it's on the
    // far side of the relay.
    let watch = |method: &'static str| {
        let client = client.clone();
        let own = ListWatch::new(method).params(serde_json::json!({ "ownOnly": true }));
        async move { client.subscribe_scoped(method, own).await.map_err(|e| format!("{method}: {e}")) }
    };
    let mut devices = watch(methods::WATCH_DEVICES).await?;
    let mut spaces = watch(methods::WATCH_SPACES).await?;
    let mut chats = watch(methods::WATCH_CHATS).await?;
    let mut sessions = watch(methods::WATCH_SESSIONS).await?;
    let mut device_rows = ListWatch::new(methods::WATCH_DEVICES);
    let mut chat_rows = ListWatch::new(methods::WATCH_CHATS);
    let mut session_rows = ListWatch::new(methods::WATCH_SESSIONS);
    // An engine older than phone widgets ends this one at once: the others go on.
    let mut phone_widgets = watch(methods::WATCH_PHONE_WIDGETS).await.ok();
    let mut seen = tokio::time::interval(SEEN_EVERY);
    // Rows of the machine itself only: an older one answers its whole view.
    let own_rows = |value: &serde_json::Value, device_of: fn(&serde_json::Value) -> Option<&str>| -> Vec<serde_json::Value> {
        value.as_array().into_iter().flatten().filter(|row| device_of(row) == Some(id)).cloned().collect()
    };
    loop {
        tokio::select! {
            frame = devices.recv() => {
                let frame = frame.ok_or("its devices watch ended")?;
                let rows: Vec<Device> = parse(own_rows(device_rows.take(frame), |row| row["id"].as_str()));
                if let Some(mut device) = rows.into_iter().next() {
                    device.last_seen_at = Some(Utc::now());
                    workspace.set_peer(id, |peer| peer.device = Some(device));
                }
            }
            frame = spaces.recv() => {
                let rows: Vec<Space> = parse(own_rows(&frame.ok_or("its projects watch ended")?, by_device));
                workspace.set_peer(id, |peer| peer.spaces = rows);
            }
            frame = chats.recv() => {
                let rows: Vec<Chat> = parse(own_rows(chat_rows.take(frame.ok_or("its chats watch ended")?), by_device));
                workspace.set_peer(id, |peer| peer.chats = rows);
            }
            frame = sessions.recv() => {
                let rows: Vec<Session> = parse(own_rows(session_rows.take(frame.ok_or("its sessions watch ended")?), by_device));
                workspace.set_peer(id, |peer| peer.sessions = rows);
            }
            frame = async { phone_widgets.as_mut().expect("checked").recv().await }, if phone_widgets.is_some() => {
                let Some(frame) = frame else {
                    phone_widgets = None;
                    continue;
                };
                let rows: Vec<commutator_proto::PhoneWidget> = parse(own_rows(&frame, by_device));
                workspace.set_peer(id, |peer| peer.phone_widgets = rows);
            }
            _ = seen.tick() => {
                workspace.set_peer(id, |peer| {
                    if let Some(device) = &mut peer.device {
                        device.last_seen_at = Some(Utc::now());
                    }
                });
            }
        }
    }
}

fn parse<T: serde::de::DeserializeOwned>(rows: Vec<serde_json::Value>) -> Vec<T> {
    rows.into_iter().filter_map(|row| serde_json::from_value(row).ok()).collect()
}

fn by_device(row: &serde_json::Value) -> Option<&str> {
    row["deviceId"].as_str()
}

