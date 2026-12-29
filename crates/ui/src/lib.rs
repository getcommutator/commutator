//! commutator-ui — the gpui viewport. Shell, sidebar, conversation, composer, terminal,
//! diff pane.
//!
//! Design: ARCHITECTURE.md §4; animation catalog docs/research/feature-inventory.md
//! §1.12; virtualization/markdown techniques docs/research/mugen-pretext.md.
//!
//! M3a foundation:
//! - [`theme`] — always-dark monochrome theme (oklch-derived neutrals), a gpui Global;
//! - [`motion`] — the commutator animation catalog over gpui `Animation` + cubic-bezier;
//! - [`state`] — `AppState` entity + `EngineHandle` (connect-or-embed engine);
//! - [`settings`] — persisted pane widths/collapse flags;
//! - [`shell`] — sidebar + main panel + right-pane scaffold + gate;
//! - [`loaders`] — commutator pulse loader, gradient spinner, boot splash.

mod account_usage;
pub mod app_menus;
pub mod app_update;
pub mod appearance;
pub mod appshots;
mod asset_http;
#[cfg(feature = "pull-request-fixture")]
pub use asset_http::AssetHttpClient;
pub mod attachments;
pub mod badges;
pub mod browser;
pub mod change_requests;
pub mod changes;
mod comment_ui;
pub mod comments;
pub mod composer;
mod composer_dock;
mod composer_markdown;
mod context_usage;
pub mod edge_fade;
pub mod rounded_clip;
pub mod file_icons;
pub mod files;
pub mod frost;
mod festive;
mod glass;
mod haptics;
pub mod history;
pub mod icons;
pub(crate) mod image_media;
pub(crate) mod image_viewer;
pub mod links;
pub mod loaders;
pub mod markdown;
pub mod masked_input;
pub mod motion;
mod new_thread_background_effects;
mod new_thread_background_image;
mod new_thread_background_mask;
mod notice;
pub use commutator_notify as notify;
pub mod onboarding;
pub mod overscroll;
pub mod pickers;
pub mod popover;
pub mod project_actions;
pub mod pull_request_detail;
mod pull_request_media;
mod pull_request_skeleton;
mod pull_request_viewed;
#[cfg(test)]
mod pull_request_test_support;
pub mod pull_requests;
pub mod queue;
pub mod guest_requests;
mod slash_catalog;
pub mod rail;
mod roll_text;
pub mod running_pill;
pub mod settings;
pub mod shell;
pub mod simulator;
pub mod smooth_scroll;
pub mod sound;
pub mod state;
pub(crate) mod surface_chrome;
pub mod syntax_cache;
pub mod terminal;
mod background_tray;
mod todo_panel;
pub(crate) mod tool_images;
pub mod theme;
pub mod theme_library;
pub mod toast;
pub mod tooltip;
pub mod transcript;
pub mod turn_changes;
pub mod typography;
pub mod visuals;
pub(crate) use commutator_proto::workspace_links;

use std::path::PathBuf;

use futures::StreamExt as _;
use gpui::{App, AppContext as _, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};

pub use state::EngineBootConfig;
pub use commutator_proto::HarnessId;

/// Everything the headed binary passes in (config/env resolution lives in
/// `apps/commutator`, not here).
#[derive(Debug, Clone)]
pub struct UiConfig {
    /// Data directory — engine stores + `ui-settings.json`.
    pub data_dir: PathBuf,
    /// Localhost IPC port: connect if an engine daemon is listening, embed if not.
    pub ipc_port: u16,
    /// Harness for doc-command runs until per-chat config lands (M4).
    pub default_harness: HarnessId,
    /// Conversation URL passed by the OS on a cold launch.
    pub initial_url: Option<String>,
}

impl UiConfig {
    fn boot(&self) -> EngineBootConfig {
        EngineBootConfig {
            data_dir: self.data_dir.clone(),
            ipc_port: self.ipc_port,
            default_harness: self.default_harness,
        }
    }
}

/// What a dock-icon reopen needs to rebuild the main window after ⌘W closed it
/// (macOS keeps the process alive with just the menu bar, like zed).
struct ReopenState {
    state: gpui::Entity<state::AppState>,
    boot: EngineBootConfig,
}

impl gpui::Global for ReopenState {}

/// Run the headed app: tokio bridge up, engine bootstrap kicked off (probe →
/// connect-or-embed), 1320×880 window (min 900×600) with [`shell::Shell`] as the
/// root view, boot splash overlaid until the engine reports ready.
pub fn run_app(config: UiConfig) {
    // Retain ownership for the whole application lifetime. The bridge's
    // default runtime has only two workers, insufficient for a desktop engine.
    let runtime = tokio::runtime::Runtime::new().expect("desktop Tokio runtime");
    let runtime_handle = runtime.handle().clone();
    let app = gpui_platform::application()
        .with_assets(icons::Assets)
        .with_http_client(asset_http::AssetHttpClient::new(runtime_handle.clone()));
    let (url_tx, mut url_rx) = futures::channel::mpsc::unbounded::<String>();
    let callback_tx = url_tx.clone();
    app.on_open_urls(move |urls| {
        for url in urls {
            let _ = callback_tx.unbounded_send(url);
        }
    });
    if let Some(url) = config.initial_url.clone() {
        let _ = url_tx.unbounded_send(url);
    }
    // Dock-icon click with no window (⌘W closed it): rebuild the main window
    // around the still-running engine — zed does the same via `on_reopen`
    // (crates/zed/src/main.rs `app.on_reopen`).
    app.on_reopen(|cx| {
        if main_shell(cx).is_none()
            && let Some(reopen) = cx.try_global::<ReopenState>()
        {
            let (state, boot) = (reopen.state.clone(), reopen.boot.clone());
            open_main_window(state, boot, cx);
        }
    });
    app.run(move |cx: &mut App| {
        gpui_tokio::init_from_handle(cx, runtime_handle);
        gpui_base::init(cx);
        let data_dir = config.boot().data_dir.clone();
        let ui_settings = settings::UiSettings::load(&data_dir);
        settings::init(ui_settings.clone(), data_dir.clone(), cx);
        let font_availability = typography::register_fonts(cx);
        // Typography first: theme installation reads the effective family, so
        // the first frame has the final font and palette without a flash.
        typography::init(
            ui_settings.ui_font_family.clone(),
            ui_settings.ui_font_size,
            ui_settings.terminal_font_family.clone(),
            ui_settings.terminal_font_size,
            ui_settings.code_font_family.clone(),
            ui_settings.code_font_size,
            font_availability,
            cx,
        );
        theme_library::init(data_dir.clone(), cx);
        appearance::init(
            ui_settings.appearance,
            ui_settings.theme_selection,
            ui_settings.surface,
            cx,
        );
        history::init(
            ui_settings.git_history_columns,
            ui_settings.git_history_column_widths,
            ui_settings.git_history_column_order,
            ui_settings.git_history_author_display,
            cx,
        );
        motion::init(
            ui_settings.reduce_motion,
            ui_settings.pause_animations_in_background,
            cx,
        );
        composer::init(cx, ui_settings.composer_send_behavior);
        terminal::panel::init(cx);
        app_menus::init(cx);
        // The site's shots and films would show "Update available" for the build they're made from.
        if !cfg!(feature = "appshots-fixture") {
            app_update::AppUpdate::init(data_dir.clone(), cx);
        }
        cx.register_url_scheme("commutator").detach();

        let state = cx.new(|cx| {
            let mut state = state::AppState::new();
            state.watch_clock_transitions(cx);
            state
        });
        let url_state = state.clone();
        cx.spawn(async move |cx| {
            while let Some(url) = url_rx.next().await {
                // A banner the background engine posted, clicked: the engine
                // opens the app on `commutator://notification/<target>`.
                if let Some(target) = notify::link_target(&url) {
                    let target = target.to_owned();
                    let _ = cx.update(|cx| open_notification_target(target, &url_state, cx));
                    continue;
                }
                url_state.update(cx, |state, cx| state.open_deep_link(&url, cx));
            }
        })
        .detach();
        // Banner clicks land on the notified chat. The AppKit delegate fires
        // mid-event, so hop through a channel rather than updating inline.
        let (click_tx, mut click_rx) = futures::channel::mpsc::unbounded::<String>();
        notify::on_click(move |chat_id| {
            let _ = click_tx.unbounded_send(chat_id);
        });
        let click_state = state.clone();
        cx.spawn(async move |cx| {
            while let Some(target) = click_rx.next().await {
                let _ = cx.update(|cx| open_notification_target(target, &click_state, cx));
            }
        })
        .detach();
        // Sessions run in the background engine, which outlives this window
        // (and posts the desktop banners); embedding stays the fallback, or
        // the choice with COMMUTATOR_EMBED_ENGINE=1. An embedded engine posts the
        // banners itself.
        commutator_engine::desktop_notify::enable();
        if std::env::var_os("COMMUTATOR_EMBED_ENGINE").is_none_or(|value| value.is_empty() || value == "0") {
            state::launch_background_engine();
        }
        state::AppState::bootstrap(state.clone(), config.boot(), cx);

        // Graceful teardown: an in-process engine drains live runs and flushes
        // doc snapshots before the process exits (remote engines outlive us).
        let quit_state = state.clone();
        cx.on_app_quit(move |cx| {
            settings::flush(cx);
            app_update::install_on_quit(cx);
            // The background engine outlives this app: banners resume at
            // once rather than after the last focus report goes stale.
            let unfocus = quit_state.read(cx).viewport_closing();
            let shutdown =
                quit_state.read(cx).engine().cloned().map(|handle| {
                    gpui_tokio::Tokio::spawn(cx, async move { handle.shutdown().await })
                });
            async move {
                if let Some(unfocus) = unfocus {
                    unfocus.await;
                }
                if let Some(task) = shutdown {
                    let _ = task.await;
                }
            }
        })
        .detach();

        cx.set_global(ReopenState {
            state: state.clone(),
            boot: config.boot(),
        });
        let _main_window = open_main_window(state, config.boot(), cx);
        #[cfg(feature = "appshots-fixture")]
        capture_main_window_from_env(_main_window, cx);
        // Native menu bar — macOS gets the standard app menu (About/Services/
        // Hide/Quit ⌘Q), Edit clipboard verbs routed to the focused input, and
        // a Window menu (⌘M/⌘W). Without this, `NSApp.mainMenu` stays nil: no
        // Cmd+Q, and nothing for the system menu bar to show. Set after
        // `open_main_window` because `Shell::new` ran `apply_keymap`
        // synchronously, so `set_menus` reads the final bindings for the ⌘-key
        // equivalents (gpui snapshots the keymap at set time).
        cx.set_menus(app_menus::app_menus());
        cx.activate(true);
    });
}

/// The site's screenshots (examples/site-shot.rs): `COMMUTATOR_CAPTURE_WINDOW=<png>` renders
/// the main window to that file once the workspace has had `COMMUTATOR_CAPTURE_DELAY_MS`
/// (8000 by default) to load, then quits. Fixture builds only: no screen-recording grant.
#[cfg(feature = "appshots-fixture")]
fn capture_main_window_from_env(window: gpui::WindowHandle<shell::Shell>, cx: &mut App) {
    let Some(path) = std::env::var_os("COMMUTATOR_CAPTURE_WINDOW") else {
        return;
    };
    let delay = std::env::var("COMMUTATOR_CAPTURE_DELAY_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
        .unwrap_or(8000);
    // `COMMUTATOR_CAPTURE_SIZE=1200x800`: set just before the capture, since a tiling
    // window manager may have resized the window by then.
    let capture_size = std::env::var("COMMUTATOR_CAPTURE_SIZE").ok().and_then(|s| {
        let (w, h) = s.split_once('x')?;
        Some(size(px(w.parse().ok()?), px(h.parse().ok()?)))
    });
    // Untyped, so the update doesn't lease the Shell that `draw` renders.
    let window: gpui::AnyWindowHandle = window.into();
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(std::time::Duration::from_millis(delay))
            .await;
        if let Some(capture_size) = capture_size {
            let _ = window.update(cx, |_, window, _| window.resize(capture_size));
            cx.background_executor()
                .timer(std::time::Duration::from_millis(800))
                .await;
        }
        if let Some(dir) = std::env::var_os("COMMUTATOR_CAPTURE_FRAMES") {
            record_frames(window, dir.into(), capture_size, cx).await;
            let _ = cx.update(|cx| cx.quit());
            return;
        }
        let saved = window.update(cx, |_, window, cx| -> anyhow::Result<()> {
            window.draw(cx).clear();
            window.render_to_image()?.save(&path)?;
            Ok(())
        });
        match saved {
            Ok(Ok(())) => eprintln!("captured {}", path.to_string_lossy()),
            Ok(Err(error)) => eprintln!("capture failed: {error:#}"),
            Err(error) => eprintln!("capture failed: {error:#}"),
        }
        let _ = cx.update(|cx| cx.quit());
    })
    .detach();
}

/// The site's films: with `COMMUTATOR_CAPTURE_FRAMES=<dir>` the capture records frames instead of
/// one shot, `f-<n>-<ms>.png`, while it replays `COMMUTATOR_CAPTURE_SCRIPT` (JSON):
/// `{"length": ms, "fps": 30, "events": [{"at": ms, "move" | "down" | "up": [x, y]} | {"at": ms, "key": "a"}]}`,
/// positions in window points. The OS draws the pointer, so the film draws its own from the script.
#[cfg(feature = "appshots-fixture")]
async fn record_frames(
    window: gpui::AnyWindowHandle,
    dir: PathBuf,
    size: Option<gpui::Size<gpui::Pixels>>,
    cx: &mut gpui::AsyncApp,
) {
    use gpui::{
        Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
        PlatformInput, point,
    };
    let script: serde_json::Value = std::env::var("COMMUTATOR_CAPTURE_SCRIPT")
        .ok()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let length = script["length"].as_u64().unwrap_or(5000);
    let frame =
        std::time::Duration::from_millis(1000 / script["fps"].as_u64().unwrap_or(30).max(1));
    let mut events = script["events"].as_array().cloned().unwrap_or_default();
    events.sort_by_key(|event| event["at"].as_u64().unwrap_or(0));
    let mut events = events.into_iter().peekable();
    let _ = std::fs::create_dir_all(&dir);
    // Encoding a PNG takes longer than a frame, so a thread writes them.
    let (tx, rx) = std::sync::mpsc::channel::<(PathBuf, image::RgbaImage)>();
    let writer = std::thread::spawn(move || {
        for (path, image) in rx {
            let _ = image.save(path);
        }
    });
    let start = std::time::Instant::now();
    let mut n = 0;
    // A move while the button is down drags; one without the button cancels a click.
    let mut pressed = false;
    loop {
        let ms = start.elapsed().as_millis() as u64;
        if ms > length {
            break;
        }
        let _ = window.update(cx, |_, window, cx| {
            // A tiling window manager may stretch the window mid-film: size it back and hold the
            // script until it is, or the clicks land on a relaid-out window.
            if let Some(size) = size
                && window.viewport_size() != size
            {
                window.resize(size);
                return;
            }
            while let Some(event) = events.next_if(|event| event["at"].as_u64().unwrap_or(0) <= ms)
            {
                let at = |key: &str| {
                    let p = event[key].as_array()?;
                    Some(point(
                        px(p.first()?.as_f64()? as f32),
                        px(p.get(1)?.as_f64()? as f32),
                    ))
                };
                let modifiers = Modifiers::default();
                if let Some(position) = at("move") {
                    window.dispatch_event(
                        PlatformInput::MouseMove(MouseMoveEvent {
                            position,
                            pressed_button: pressed.then_some(MouseButton::Left),
                            modifiers,
                        }),
                        cx,
                    );
                }
                if let Some(position) = at("down") {
                    pressed = true;
                    window.dispatch_event(
                        PlatformInput::MouseDown(MouseDownEvent {
                            button: MouseButton::Left,
                            position,
                            modifiers,
                            click_count: 1,
                            first_mouse: false,
                        }),
                        cx,
                    );
                }
                if let Some(position) = at("up") {
                    pressed = false;
                    window.dispatch_event(
                        PlatformInput::MouseUp(MouseUpEvent {
                            button: MouseButton::Left,
                            position,
                            modifiers,
                            click_count: 1,
                        }),
                        cx,
                    );
                }
                // A character types itself; a longer name ("enter", "escape") presses that key,
                // and a chord ("cmd-r") presses it with its modifiers.
                if let Some(text) = event["key"].as_str() {
                    let keystroke = if text.chars().count() > 1 && text.contains('-') {
                        match Keystroke::parse(text) {
                            Ok(keystroke) => keystroke,
                            Err(_) => continue,
                        }
                    } else if text.chars().count() > 1 {
                        Keystroke {
                            modifiers,
                            key: text.to_string(),
                            key_char: None,
                        }
                    } else {
                        let key = match text {
                            " " => "space".to_string(),
                            text => text.to_lowercase(),
                        };
                        Keystroke {
                            modifiers: Modifiers {
                                shift: text != key && text != " ",
                                ..modifiers
                            },
                            key,
                            key_char: Some(text.to_string()),
                        }
                    };
                    window.dispatch_keystroke(keystroke, cx);
                }
            }
            window.draw(cx).clear();
            if let Ok(image) = window.render_to_image() {
                let _ = tx.send((dir.join(format!("f-{n:05}-{ms:06}.png")), image));
            }
        });
        n += 1;
        cx.background_executor().timer(frame).await;
    }
    drop(tx);
    let _ = writer.join();
    eprintln!("captured {n} frames to {}", dir.to_string_lossy());
}

/// Bring Commutator forward, reopening the main window first if ⌘W closed it.
pub(crate) fn activate_main_window(cx: &mut App) {
    cx.activate(true);
    if main_shell(cx).is_none()
        && let Some(reopen) = cx.try_global::<ReopenState>()
    {
        let (state, boot) = (reopen.state.clone(), reopen.boot.clone());
        open_main_window(state, boot, cx);
    }
}

/// The main window's shell, not a thread window's.
fn main_shell(cx: &App) -> Option<gpui::WindowHandle<shell::Shell>> {
    cx.windows()
        .into_iter()
        .filter_map(|window| window.downcast::<shell::Shell>())
        .find(|window| window.read(cx).is_ok_and(|shell| !shell.thread_window))
}

/// The open thread windows, one per chat.
#[derive(Default)]
struct ThreadWindows(std::collections::HashMap<String, gpui::AnyWindowHandle>);

impl gpui::Global for ThreadWindows {}

/// Whether `chat_id` is open in a window of its own.
pub(crate) fn thread_window_open(chat_id: &str, cx: &App) -> bool {
    cx.try_global::<ThreadWindows>()
        .is_some_and(|windows| windows.0.contains_key(chat_id))
}

/// Bring `chat_id`'s thread window forward. False when it has none.
pub(crate) fn reveal_thread_window(chat_id: &str, cx: &mut App) -> bool {
    let Some(handle) = cx
        .try_global::<ThreadWindows>()
        .and_then(|windows| windows.0.get(chat_id).copied())
    else {
        return false;
    };
    cx.activate(true);
    handle
        .update(cx, |_, window, _| window.activate_window())
        .is_ok()
}

/// Close `chat_id`'s thread window ("Bring back here").
pub(crate) fn close_thread_window(chat_id: &str, cx: &mut App) {
    let handle = cx
        .try_global::<ThreadWindows>()
        .and_then(|windows| windows.0.get(chat_id).copied());
    if let Some(handle) = handle {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
}

/// Show `chat_id` in the main window: where a thread window sends the chats
/// it doesn't show.
pub(crate) fn open_chat_in_main_window(chat_id: String, cx: &mut App) {
    if reveal_thread_window(&chat_id, cx) {
        return;
    }
    activate_main_window(cx);
    if let Some(shell) = main_shell(cx) {
        let _ = shell.update(cx, |shell, window, cx| {
            window.activate_window();
            shell.open_chat(chat_id, cx);
        });
    }
}

/// Run an app-wide action (the palette, a new chat, settings) in the main
/// window, which comes forward: a thread window has no place for it.
pub(crate) fn dispatch_in_main_window(action: Box<dyn gpui::Action>, cx: &mut App) {
    activate_main_window(cx);
    if let Some(shell) = main_shell(cx) {
        let _ = shell.update(cx, |_, window, cx| {
            window.activate_window();
            window.dispatch_action(action, cx);
        });
    }
}

/// Open `chat_id` in a window of its own, as T3 Code's thread windows: the
/// chat with its panes and terminal, no sidebar, over the main window's
/// engine connection. A chat has one such window; asking again brings it
/// forward. It closes itself when the chat is archived or deleted.
pub(crate) fn open_thread_window(chat_id: String, cx: &mut App) {
    if reveal_thread_window(&chat_id, cx) {
        return;
    }
    let Some(reopen) = cx.try_global::<ReopenState>() else {
        return;
    };
    let (main, boot) = (reopen.state.clone(), reopen.boot.clone());
    let state = state::AppState::follow(&main, chat_id.clone(), cx);
    let bounds = Bounds::centered(None, size(px(1000.), px(800.)), cx);
    let options = WindowOptions {
        window_min_size: Some(size(px(700.), px(500.))),
        ..main_window_options(bounds, None, cx)
    };
    let id = chat_id.clone();
    let opened = cx.open_window(options, move |window, cx| {
        window.set_rem_size(px(typography::font_size(cx).pixels()));
        window.set_root_cached(true);
        appearance::observe_window(window, cx).detach();
        let shell = cx.new(|cx| {
            // The window's name is the chat's; the chat archived or deleted closes it.
            cx.observe_in(&state, window, {
                let id = id.clone();
                move |_, state, window, cx| {
                    let state = state.read(cx);
                    let chat = state.chats.iter().find(|chat| chat.id == id);
                    match chat {
                        Some(chat) if !chat.archived => window.set_window_title(
                            chat.title.as_deref().unwrap_or("New session"),
                        ),
                        _ if state.chats_synced => window.remove_window(),
                        _ => {}
                    }
                }
            })
            .detach();
            let released = id.clone();
            cx.on_release(move |_, cx| {
                cx.default_global::<ThreadWindows>().0.remove(&released);
                cx.refresh_windows();
            })
            .detach();
            shell::Shell::new_thread_window(state, boot, cx)
        });
        let weak_shell = shell.downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            weak_shell
                .update(cx, |shell, cx| shell.prepare_window_close(cx))
                .unwrap_or(true)
        });
        shell
    });
    match opened {
        Ok(handle) => {
            cx.default_global::<ThreadWindows>()
                .0
                .insert(chat_id, handle.into());
            // The main window shows the chat's "in its own window" state.
            cx.refresh_windows();
        }
        Err(error) => {
            tracing::error!(%error, "could not open a thread window");
            return;
        }
    }
    appearance::reapply_window_background(cx);
}

/// A clicked banner: bring Commutator forward on its chat or settings destination,
/// reopening the main window first if ⌘W closed it.
fn open_notification_target(target: String, state: &gpui::Entity<state::AppState>, cx: &mut App) {
    if reveal_thread_window(&target, cx) {
        return;
    }
    activate_main_window(cx);
    match main_shell(cx) {
        Some(shell) => {
            let _ = shell.update(cx, |shell, window, cx| {
                window.activate_window();
                if target == notify::AGENT_UPDATES_TARGET {
                    shell.open_settings(shell::SettingsSection::Harnesses, cx);
                } else {
                    shell.open_chat(target, cx);
                }
            });
        }
        None if target != notify::AGENT_UPDATES_TARGET => {
            state.update(cx, |state, cx| state.select_chat(Some(target), cx))
        }
        None => {}
    }
}

fn restored_main_window_bounds(cx: &App) -> (Bounds<gpui::Pixels>, Option<gpui::DisplayId>) {
    let fallback = (Bounds::centered(None, size(px(1320.), px(880.)), cx), None);
    let Some(saved) = settings::current(cx).window_geometry else {
        return fallback;
    };
    let displays = cx.displays();
    let primary = cx
        .primary_display()
        .and_then(|primary| {
            displays
                .iter()
                .position(|display| display.id() == primary.id())
        })
        .unwrap_or(0);
    let geometries: Vec<_> = displays
        .iter()
        .map(|display| {
            let mut geometry = settings::WindowGeometry::from_bounds(display.visible_bounds());
            geometry.display_uuid = display.uuid().ok();
            geometry
        })
        .collect();
    saved
        .restore(&geometries, primary)
        .map_or(fallback, |(index, geometry)| {
            (geometry.bounds(), Some(displays[index].id()))
        })
}

fn save_main_window_geometry(window: &gpui::Window, cx: &mut App) {
    save_window_geometry(window, true, cx);
}

/// `query_display: false` keeps the display recorded by the last bounds
/// change. The close path must not query displays: on X11 the should-close
/// callback runs while the platform client is mutably borrowed, and the
/// display lookup panicked — killing the app before its quit hooks (engine
/// drain, install-on-quit) could run.
fn save_window_geometry(window: &gpui::Window, query_display: bool, cx: &mut App) {
    if window.is_fullscreen() {
        return;
    }
    // macos infers maximization from screen-sized bounds, including ordinary
    // windows; other desktop backends report a distinct maximized variant.
    let WindowBounds::Windowed(bounds) = window.window_bounds() else {
        return;
    };
    let mut geometry = settings::WindowGeometry::from_bounds(bounds);
    geometry.display_uuid = if query_display {
        window.display(cx).and_then(|display| display.uuid().ok())
    } else {
        settings::current(cx)
            .window_geometry
            .and_then(|saved| saved.display_uuid)
    };
    if geometry.is_valid() {
        settings::update(settings::SavePolicy::Debounced, cx, |settings| {
            settings.window_geometry = Some(geometry);
        });
    }
}

fn observe_main_window_geometry<T: 'static>(window: &mut gpui::Window, cx: &gpui::Context<T>) {
    cx.observe_window_bounds(window, |_, window, cx| {
        save_main_window_geometry(window, cx);
    })
    .detach();
}

fn open_main_window(
    state: gpui::Entity<state::AppState>,
    boot: EngineBootConfig,
    cx: &mut App,
) -> gpui::WindowHandle<shell::Shell> {
    let (bounds, display_id) = restored_main_window_bounds(cx);
    let handle = cx
        .open_window(
            main_window_options(bounds, display_id, cx),
            move |window, cx| {
                window.set_rem_size(px(typography::font_size(cx).pixels()));
                // The shell renders when it or what it reads changes, not with
                // every spinner frame.
                window.set_root_cached(true);
                // React to the user flipping macOS between light and dark. Detached:
                // the subscription lives as long as the window does, and the window
                // owns nothing that would drop it early.
                appearance::observe_window(window, cx).detach();
                let shell = cx.new(|cx| {
                    observe_main_window_geometry(window, cx);
                    shell::Shell::new(state, boot, cx)
                });
                save_main_window_geometry(window, cx);
                let weak_shell = shell.downgrade();
                window.on_window_should_close(cx, move |window, cx| {
                    let should_close = weak_shell
                        .update(cx, |shell, cx| shell.prepare_window_close(cx))
                        .unwrap_or(true);
                    if should_close {
                        save_window_geometry(window, false, cx);
                        settings::flush(cx);
                    }
                    should_close
                });
                shell
            },
        )
        .expect("failed to open window");
    // Belt and braces: assert the blur once the window actually exists. The
    // `WindowOptions` value is applied during creation, before the view is
    // attached; re-pushing it here means a window is never left opaque.
    appearance::reapply_window_background(cx);
    handle
}

fn main_window_options(
    bounds: Bounds<gpui::Pixels>,
    display_id: Option<gpui::DisplayId>,
    cx: &App,
) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        display_id,
        window_min_size: Some(size(px(900.), px(600.))),
        // `kind` is deliberately left at its default `WindowKind::Normal`
        // (gpui platform.rs WindowOptions::default), which on macOS maps
        // to `NSNormalWindowLevel` (gpui_macos window.rs) — same as zed's
        // main window. Nothing here raises the window level or touches
        // presentation options; the "menu bar never appears" symptom came
        // from the missing `set_menus` call (nil `NSApp.mainMenu`), not
        // from window kind/level, and `appears_transparent` only affects
        // the titlebar, not the menu bar.
        // macOS: frameless-inset chrome like the original Electron app
        // (`titleBarStyle: "hiddenInset"`, traffic lights at 14,15 —
        // feature-inventory §1.1). The strip is custom-drawn. Windows
        // still needs a native title for taskbar previews and Alt+Tab. On
        // Linux/Windows `appears_transparent` hides the system titlebar
        // for our custom-drawn chrome; harmless where unsupported.
        titlebar: Some(TitlebarOptions {
            title: cfg!(target_os = "windows").then(|| "Commutator".into()),
            appears_transparent: true,
            // Native lights are 14px tall: top 14 → center 21, matching
            // the 38px titlebar row with 4px top-only content padding.
            traffic_light_position: Some(gpui::point(px(14.), px(14.))),
        }),
        // Our own titlebar strip drags the window (WindowControlArea::
        // Drag + start_window_move) — mark the content view app-owned
        // so AppKit neither dead-zones the strip nor delays clicks.
        app_owns_titlebar_drag: true,
        // Linux: request client-side decorations — commutator draws its own
        // unified titlebar and (under CSD) its own caption buttons
        // (shell.rs `render_linux_caption_controls`). Leaving this unset
        // requests SERVER decorations, which stacked a compositor
        // titlebar on top of the app's chrome under sway/KDE, while
        // compositors without SSD support (GNOME) went client-side
        // anyway — frameless, and before the shell drew caption buttons,
        // with no window controls at all. The compositor can still
        // override via xdg-decoration negotiation; the shell re-resolves
        // what to draw every frame.
        window_decorations: cfg!(target_os = "linux")
            .then_some(gpui::WindowDecorations::Client),
        // Frosted shell (macOS): blur the desktop behind the window; the
        // shell paints its frost surface translucent so the sidebar reads
        // as glass (shell.rs root). Elsewhere blur support is compositor
        // roulette — stay opaque.
        // One source of truth with the re-apply loop in `appearance::apply`
        // — if these two ever disagree, vibrancy dies on the first theme
        // change and never comes back.
        window_background: theme::Theme::of(cx).window_background_appearance(),
        app_id: Some("commutator".into()),
        ..Default::default()
    }
}
