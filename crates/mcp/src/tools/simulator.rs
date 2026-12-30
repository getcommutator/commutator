//! This Mac's iOS simulators, in a tab beside the agent's chat: list and open
//! them, see the screen, touch it and type. The calls go the browser tools'
//! way (`browser.rs`), to the app's window.

use serde_json::json;

use super::{ToolDef, browser::object};

pub(super) const NAMES: [&str; 4] =
    ["simulator_devices", "simulator_open", "simulator_screenshot", "simulator_act"];

/// Simulators come with the full Xcode: the selected one, else the usual place.
pub(super) fn available() -> bool {
    cfg!(target_os = "macos")
        && [
            std::fs::read_link("/var/db/xcode_select_link").ok(),
            Some("/Applications/Xcode.app/Contents/Developer".into()),
        ]
        .into_iter()
        .flatten()
        .any(|dir| dir.join("usr/bin/simctl").exists())
}

pub(super) fn catalog() -> Vec<ToolDef> {
    let device = json!({ "type": "string", "description": "A simulator's id or name. Omit for the one the chat shows, else its newest tab." });
    vec![
        ToolDef {
            name: NAMES[0],
            description: "This Mac's iOS simulators, running ones first: `id` (the udid `xcrun simctl` takes), `name`, `runtime` and whether it's `running`.",
            input_schema: object(json!({}), &[]),
        },
        ToolDef {
            name: NAMES[1],
            description: "Show an iOS simulator in a tab beside this chat, where the person watches, starting it if it's off; returns its screen as an image. Without `device`: the chat's own tab, else a running simulator. Opening one that Xcode's DeviceHub holds restarts its home screen, so launch your app after it. Install and launch apps from the shell: `xcrun simctl install <id> <app>`, `xcrun simctl launch <id> <bundle id>`, `xcrun simctl openurl <id> <url>`.",
            input_schema: object(
                json!({ "device": { "type": "string", "description": "A simulator's id or name, from simulator_devices." } }),
                &[],
            ),
        },
        ToolDef {
            name: NAMES[2],
            description: "The screen of the simulator beside this chat, as an image, with its `width` and `height`: simulator_act's points are pixels of this image.",
            input_schema: object(json!({ "device": device }), &[]),
        },
        ToolDef {
            name: NAMES[3],
            description: "Act on the simulator beside this chat as a person would, and get its screen back as an image a moment later (still loading? look again with simulator_screenshot): `tap`, `double_tap`, `long_press` at `x`, `y`; `swipe` from `x`, `y` to `to_x`, `to_y` (the content follows the finger: swipe up to scroll down); `type` types `text` at the cursor (tap the field first; iOS may capitalize or correct it as it does for a person, so look at the result; what a US keyboard can't type is pasted); `press` a `key`; `rotate` a quarter to the left. Points are pixels of the last screenshot. One action at a time: wait for each answer.",
            input_schema: object(
                json!({
                    "device": device,
                    "action": { "type": "string", "enum": ["tap", "double_tap", "long_press", "swipe", "type", "press", "rotate"] },
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "to_x": { "type": "number" },
                    "to_y": { "type": "number" },
                    "text": { "type": "string", "description": "For type." },
                    "key": { "type": "string", "description": "For press: the device's `home` or `lock`, or a key or chord: `enter`, `backspace`, `escape`, `tab`, `up`, `cmd+a`." }
                }),
                &["action"],
            ),
        },
    ]
}
