//! The last command and skill catalog each agent advertised per device and
//! checkout, so the `/` menu opens with rows at once (after a restart too)
//! while discovery — a cold start of the agent's CLI — refreshes it behind.
//!
//! Kept on this machine in `{data_dir}/slash-catalog.json`.

use std::collections::HashMap;
use std::path::PathBuf;

use commutator_proto::{SlashCommand, invocation::Skill};
use gpui::{App, AppContext as _, Global};
use serde::{Deserialize, Serialize};

const FILE_NAME: &str = "slash-catalog.json";
/// Catalogs remembered; the least recently fetched go first.
const MAX_CATALOGS: usize = 32;
/// A prefetch skips discovery for a catalog this fresh; opening `/` still
/// refreshes it.
pub(crate) const FRESH_SECS: i64 = 300;

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Catalog {
    /// When it was fetched (unix seconds).
    pub at: i64,
    pub commands: Vec<SlashCommand>,
    pub skills: Vec<Skill>,
}

#[derive(Default)]
struct Store {
    dir: Option<PathBuf>,
    loaded: bool,
    catalogs: HashMap<String, Catalog>,
}

impl Global for Store {}

fn store(cx: &mut App) -> &mut Store {
    if !cx.has_global::<Store>() {
        cx.set_global(Store {
            dir: crate::settings::data_dir(cx),
            ..Default::default()
        });
    }
    let store = cx.global_mut::<Store>();
    if !store.loaded {
        store.loaded = true;
        store.catalogs = store
            .dir
            .as_ref()
            .and_then(|dir| std::fs::read(dir.join(FILE_NAME)).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
    }
    store
}

/// The catalog's identity across restarts and reconnects: the discovery
/// params without the chat or space that only route to the same checkout.
pub(crate) fn key(params: &serde_json::Value) -> String {
    let mut params = params.clone();
    if let Some(map) = params.as_object_mut() {
        map.remove("chatId");
        map.remove("spaceId");
    }
    params.to_string()
}

pub(crate) fn get(cx: &mut App, key: &str) -> Option<Catalog> {
    store(cx).catalogs.get(key).cloned()
}

pub(crate) fn put(cx: &mut App, key: String, commands: Vec<SlashCommand>, skills: Vec<Skill>) {
    let store = store(cx);
    store.catalogs.insert(
        key,
        Catalog {
            at: chrono::Utc::now().timestamp(),
            commands,
            skills,
        },
    );
    evict(&mut store.catalogs);
    let (Some(dir), Ok(bytes)) = (store.dir.clone(), serde_json::to_vec(&store.catalogs)) else {
        return;
    };
    // A lost write only costs one cold `/` open.
    cx.background_spawn(async move {
        let _ = std::fs::write(dir.join(FILE_NAME), bytes);
    })
    .detach();
}

fn evict(catalogs: &mut HashMap<String, Catalog>) {
    if catalogs.len() > MAX_CATALOGS {
        let mut ages: Vec<i64> = catalogs.values().map(|c| c.at).collect();
        ages.sort_unstable();
        let cutoff = ages[catalogs.len() - MAX_CATALOGS];
        catalogs.retain(|_, c| c.at >= cutoff);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_ignores_routing_and_eviction_keeps_the_newest() {
        let a = serde_json::json!({"chatId": "a", "targetDeviceId": "d", "cwd": "/x", "harness": "claude"});
        let b = serde_json::json!({"spaceId": "s", "targetDeviceId": "d", "cwd": "/x", "harness": "claude"});
        assert_eq!(key(&a), key(&b));
        let mut catalogs: HashMap<String, Catalog> = (0..MAX_CATALOGS as i64 + 3)
            .map(|at| {
                (
                    at.to_string(),
                    Catalog {
                        at,
                        commands: vec![],
                        skills: vec![],
                    },
                )
            })
            .collect();
        evict(&mut catalogs);
        assert_eq!(catalogs.len(), MAX_CATALOGS);
        assert!(
            !catalogs.contains_key("0")
                && catalogs.contains_key(&(MAX_CATALOGS as i64 + 2).to_string())
        );
    }
}
