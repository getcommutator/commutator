//! `commutator-menu`: the background engine's menu bar item (macOS). The
//! engine starts it from the app's `Contents/Helpers` and owns it: its status
//! comes as JSON lines on stdin, Stop Engine answers `stop` on stdout, and
//! stdin closing (the engine gone) ends it. Why it is a process of its own:
//! `menu_bar` in crates/engine/src/managed.rs.

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    menu::run();
}

#[cfg(target_os = "macos")]
mod menu {
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::io::{BufRead, Write};
    use std::sync::Mutex;

    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject, Sel};
    use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
    use objc2_app_kit::{
        NSAlert, NSAlertFirstButtonReturn, NSApplication, NSApplicationActivationPolicy, NSBezierPath,
        NSCellImagePosition, NSColor, NSImage, NSMenu, NSMenuDelegate, NSMenuItem, NSStatusBar,
        NSStatusItem, NSVariableStatusItemLength,
    };
    use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
    use serde_json::Value;

    /// The engine's last status line (from the stdin thread).
    static STATUS: Mutex<Option<Value>> = Mutex::new(None);

    thread_local! {
        static ITEM: RefCell<Option<(Retained<NSStatusItem>, Retained<Target>)>> = const { RefCell::new(None) };
    }

    unsafe extern "C" {
        static _dispatch_main_q: c_void;
        fn dispatch_async_f(queue: *const c_void, context: *mut c_void, work: extern "C" fn(*mut c_void));
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "CommutatorMenuTarget"]
        struct Target;

        impl Target {
            #[unsafe(method(openApp:))]
            fn open_app(&self, _sender: Option<&AnyObject>) {
                open_app();
            }

            #[unsafe(method(stopEngine:))]
            fn stop_engine(&self, _sender: Option<&AnyObject>) {
                stop_engine(self.mtm());
            }
        }

        unsafe impl NSObjectProtocol for Target {}

        unsafe impl NSMenuDelegate for Target {
            #[unsafe(method(menuNeedsUpdate:))]
            fn menu_needs_update(&self, menu: &NSMenu) {
                fill(menu, self);
            }
        }
    );

    pub fn run() {
        let mtm = MainThreadMarker::new().expect("the menu bar item runs on the main thread");
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        let target: Retained<Target> = unsafe { msg_send![Target::alloc(mtm), init] };
        let menu = NSMenu::new(mtm);
        menu.setDelegate(Some(ProtocolObject::from_ref(&*target)));
        item.setMenu(Some(&menu));
        if let Some(button) = item.button(mtm) {
            button.setImage(Some(&glyph(mtm)));
            button.setImagePosition(NSCellImagePosition::ImageLeft);
        }
        show(&item, mtm);
        ITEM.set(Some((item, target)));
        std::thread::spawn(read_engine);
        app.run();
    }

    /// Status lines until the engine closes our stdin: then we go with it.
    fn read_engine() {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            let Ok(status) = serde_json::from_str(&line) else { continue };
            *STATUS.lock().unwrap() = Some(status);
            unsafe {
                dispatch_async_f(&raw const _dispatch_main_q, std::ptr::null_mut(), refresh);
            }
        }
        std::process::exit(0);
    }

    extern "C" fn refresh(_: *mut c_void) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        ITEM.with_borrow(|item| {
            if let Some((item, _)) = item {
                show(item, mtm);
            }
        });
    }

    fn status() -> Option<Value> {
        STATUS.lock().unwrap().clone()
    }

    fn count(status: &Option<Value>, key: &str) -> usize {
        status.as_ref().and_then(|s| s[key].as_u64()).unwrap_or(0) as usize
    }

    /// Beside the glyph, how many chats work (none when idle), as the
    /// Dynamic Island's compact view shows it.
    fn show(item: &NSStatusItem, mtm: MainThreadMarker) {
        let status = status();
        let Some(button) = item.button(mtm) else { return };
        let working = count(&status, "working");
        let title = if working > 0 { format!(" {working}") } else { String::new() };
        button.setTitle(&NSString::from_str(&title));
        button.setToolTip(Some(&NSString::from_str(&format!("Commutator Engine: {}", activity(&status)))));
    }

    /// The iOS Live Activity's mark (WorkingGlyph.swift: six ring segments
    /// round a dot, on an 824-unit grid centred at 512), as a template image.
    fn glyph(mtm: MainThreadMarker) -> Retained<NSImage> {
        const SIZE: f64 = 18.0;
        let s = SIZE / 824.0;
        let c = NSPoint::new(SIZE / 2.0, SIZE / 2.0);
        // The cuts between segments are 64 units wide with parallel edges.
        let (outer, inner, half_gap) = (410.0 * s, 225.0 * s, 32.0 * s);
        let outer_half = 30.0 - (half_gap / outer).asin().to_degrees();
        let inner_half = 30.0 - (half_gap / inner).asin().to_degrees();
        let image = NSImage::initWithSize(NSImage::alloc(), NSSize::new(SIZE, SIZE));
        #[allow(deprecated)]
        image.lockFocus();
        let path = NSBezierPath::bezierPath();
        for k in 0..6 {
            let mid = 30.0 + 60.0 * k as f64;
            // Its own subpath: an arc otherwise draws a line from the last point.
            let start = (mid - outer_half).to_radians();
            path.moveToPoint(NSPoint::new(c.x + outer * start.cos(), c.y + outer * start.sin()));
            path.appendBezierPathWithArcWithCenter_radius_startAngle_endAngle_clockwise(
                c, outer, mid - outer_half, mid + outer_half, false,
            );
            path.appendBezierPathWithArcWithCenter_radius_startAngle_endAngle_clockwise(
                c, inner, mid + inner_half, mid - inner_half, true,
            );
            path.closePath();
        }
        let dot = 120.0 * s;
        path.appendBezierPathWithOvalInRect(NSRect::new(
            NSPoint::new(c.x - dot, c.y - dot),
            NSSize::new(dot * 2.0, dot * 2.0),
        ));
        NSColor::blackColor().set();
        path.fill();
        #[allow(deprecated)]
        image.unlockFocus();
        image.setTemplate(true);
        image.setAccessibilityDescription(Some(&NSString::from_str("Commutator Engine")));
        let _ = mtm;
        image
    }

    /// "Idle", or what works now. Pure.
    pub(super) fn activity(status: &Option<Value>) -> String {
        if status.is_none() {
            return "starting…".into();
        }
        let chats = match count(status, "working") {
            0 => None,
            1 => Some("1 chat working".to_string()),
            n => Some(format!("{n} chats working")),
        };
        let terminals = match count(status, "terminals") {
            0 => None,
            1 => Some("1 terminal open".to_string()),
            n => Some(format!("{n} terminals open")),
        };
        match (chats, terminals) {
            (None, None) => "idle".into(),
            (chats, terminals) => [chats, terminals].into_iter().flatten().collect::<Vec<_>>().join(" · "),
        }
    }

    /// Rebuilt each time the menu opens, from the last status.
    fn fill(menu: &NSMenu, target: &Target) {
        let mtm = target.mtm();
        let status = status();
        let add = |title: &str, action: Option<Sel>| {
            let item = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &NSString::from_str(title),
                    action,
                    &NSString::from_str(""),
                )
            };
            if action.is_some() {
                unsafe { item.setTarget(Some(target)) };
            }
            menu.addItem(&item);
            item
        };
        menu.removeAllItems();
        let version = status.as_ref().and_then(|s| s["version"].as_str()).unwrap_or_default();
        add(&format!("Commutator Engine {version}"), None);
        add(&format!("Running · {}", activity(&status)), None);
        if status.as_ref().is_some_and(|s| s["stale"].as_bool() == Some(true)) {
            add("A newer engine is installed: stop this one to start it", None);
        }
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        if std::env::var_os(APP_ENV).is_some() {
            add("Open Commutator", Some(sel!(openApp:)));
        }
        add("Stop Engine", Some(sel!(stopEngine:))).setToolTip(Some(&NSString::from_str(
            "If the app is open, it starts the engine again",
        )));
    }

    /// `commutator_launch::APP_ENV`: the app's bundle, set on the engine by
    /// the app that started it (and so on us).
    const APP_ENV: &str = "COMMUTATOR_APP";

    fn open_app() {
        let Some(app) = std::env::var_os(APP_ENV) else { return };
        let _ = std::process::Command::new("/usr/bin/open")
            .arg("-a")
            .arg(app)
            .spawn()
            .and_then(|mut child| child.wait());
    }

    /// Asks first when it would interrupt something.
    fn stop_engine(mtm: MainThreadMarker) {
        let status = status();
        let (working, terminals) = (count(&status, "working"), count(&status, "terminals"));
        if working + terminals > 0 {
            let alert = NSAlert::new(mtm);
            alert.setMessageText(&NSString::from_str("Stop the engine?"));
            alert.setInformativeText(&NSString::from_str(&stop_consequences(working, terminals)));
            alert.addButtonWithTitle(&NSString::from_str("Stop"));
            alert.addButtonWithTitle(&NSString::from_str("Cancel"));
            #[allow(deprecated)]
            NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
            if alert.runModal() != NSAlertFirstButtonReturn {
                return;
            }
        }
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "stop").and_then(|()| out.flush());
    }

    /// Pure.
    pub(super) fn stop_consequences(working: usize, terminals: usize) -> String {
        let chats = match working {
            0 => None,
            1 => Some("1 working chat stops; it picks up again when the engine starts.".to_string()),
            n => Some(format!("{n} working chats stop; they pick up again when the engine starts.")),
        };
        let terminals = match terminals {
            0 => None,
            1 => Some("1 open terminal closes.".to_string()),
            n => Some(format!("{n} open terminals close.")),
        };
        [chats, terminals].into_iter().flatten().collect::<Vec<_>>().join(" ")
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn activity_says_what_runs() {
            assert_eq!(activity(&None), "starting…");
            assert_eq!(activity(&Some(serde_json::json!({"working": 0, "terminals": 0}))), "idle");
            assert_eq!(
                activity(&Some(serde_json::json!({"working": 2, "terminals": 1}))),
                "2 chats working · 1 terminal open"
            );
            assert_eq!(stop_consequences(1, 0), "1 working chat stops; it picks up again when the engine starts.");
        }
    }
}
