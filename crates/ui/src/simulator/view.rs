//! The simulator tab: a list of the installed devices, then the chosen one's
//! screen.

pub mod agent;

use std::{
    cell::Cell,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, App, Bounds, Context, Corners, FocusHandle, Focusable, IntoElement, KeyDownEvent,
    KeyUpEvent, Modifiers, ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, Render, ScrollDelta, ScrollWheelEvent, SharedString, Size,
    Subscription, Task, TouchPhase, Window, div, point, prelude::*, px, size,
};

use super::{
    TitleChanged,
    device::{self, Button, Device, Phase, Screen, Turn},
};
use crate::{
    icons,
    settings::widgets::{ActionTone, text_action},
    surface_chrome,
    theme::Theme,
};

/// How long a device may take from `simctl boot` to its first picture; the
/// first boot after installing a runtime takes minutes on a busy Mac.
const BOOT_LIMIT: Duration = Duration::from_secs(300);
/// A mouse wheel has no end: the finger lifts when it has been still this long.
const WHEEL_LIFT: Duration = Duration::from_millis(150);

/// Whether this Mac has simulators to show.
pub fn available() -> bool {
    device::developer_dir().is_some()
}

enum Stage {
    Choosing,
    Starting(Device),
    Live(Device, Screen),
}

/// A finger the scroll wheel moves.
struct ScrollTouch {
    from: (f64, f64),
    at: (f64, f64),
}

pub struct SimulatorSurface {
    focus: FocusHandle,
    stage: Stage,
    /// `None` while the list loads.
    devices: Option<Vec<Device>>,
    notice: Option<String>,
    /// Its input went to DeviceHub ([`device::input_taken`]).
    taken: bool,
    /// Where the picture was last painted.
    picture: Rc<Cell<Bounds<Pixels>>>,
    touching: bool,
    scroll: Option<ScrollTouch>,
    /// Fingers are on the trackpad; what comes after them is momentum, which
    /// iOS makes itself.
    trackpad: bool,
    keys: Vec<u32>,
    modifiers: [bool; 3],
    /// How the device is held, once turned here: an app or an iPhone may not
    /// draw every way round, and the next turn goes on from this one.
    held: Option<Turn>,
    /// Listing, starting, or following the screen: one at a time.
    work: Task<()>,
    lift: Task<()>,
    _blur: Subscription,
}

impl gpui::EventEmitter<TitleChanged> for SimulatorSurface {}

impl Focusable for SimulatorSurface {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SimulatorSurface {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let blur = cx.on_blur(&focus, window, |this, _, _| this.release_keys());
        let mut this = Self {
            focus,
            stage: Stage::Choosing,
            devices: None,
            notice: None,
            taken: false,
            picture: Rc::default(),
            touching: false,
            scroll: None,
            trackpad: false,
            keys: Vec::new(),
            modifiers: [false; 3],
            held: None,
            work: Task::ready(()),
            lift: Task::ready(()),
            _blur: blur,
        };
        this.choose(None, cx);
        this
    }

    pub fn title(&self) -> SharedString {
        match &self.stage {
            Stage::Choosing => "Simulator".into(),
            Stage::Starting(device) | Stage::Live(device, _) => device.name.clone().into(),
        }
    }

    fn screen(&self) -> Option<&Screen> {
        match &self.stage {
            Stage::Live(_, screen) => Some(screen),
            _ => None,
        }
    }

    fn set_stage(&mut self, stage: Stage, cx: &mut Context<Self>) {
        self.release_keys();
        self.touching = false;
        self.scroll = None;
        self.held = None;
        self.taken = false;
        self.stage = stage;
        cx.emit(TitleChanged);
        cx.notify();
    }

    /// Back to the list, read afresh; `notice` says why.
    fn choose(&mut self, notice: Option<String>, cx: &mut Context<Self>) {
        self.set_stage(Stage::Choosing, cx);
        self.notice = notice;
        self.devices = None;
        self.work = cx.spawn(async move |this, cx| {
            let found = cx.background_spawn(async { device::list(&developer_dir()?) }).await;
            let _ = this.update(cx, |this, cx| {
                match found {
                    Ok(devices) => this.devices = Some(devices),
                    Err(error) => {
                        this.devices = Some(Vec::new());
                        this.notice = Some(error);
                    }
                }
                cx.notify();
            });
        });
    }

    /// Boots the device if it is off, and shows it once it has a screen.
    fn open(&mut self, device: Device, cx: &mut Context<Self>) {
        self.notice = None;
        self.set_stage(Stage::Starting(device.clone()), cx);
        self.work = cx.spawn(async move |this, cx| {
            match start(&device, cx).await {
                Ok(screen) => {
                    let changes = screen.changes();
                    let live = this.update(cx, |this, cx| {
                        this.set_stage(Stage::Live(device.clone(), screen), cx);
                        this.check_input(cx);
                    });
                    if live.is_err() {
                        return;
                    }
                    loop {
                        changes.next().await;
                        // A resize takes the surface away for a moment; a
                        // shutdown takes it for good.
                        if !changes.has_picture() {
                            cx.background_executor().timer(Duration::from_secs(1)).await;
                            if !changes.has_picture() {
                                break;
                            }
                        }
                        if this.update(cx, |_, cx| cx.notify()).is_err() {
                            return;
                        }
                    }
                    let _ = this.update(cx, |this, cx| {
                        this.choose(Some(format!("{} was shut down.", device.name)), cx)
                    });
                }
                Err(error) => {
                    let _ = this.update(cx, |this, cx| this.choose(Some(error), cx));
                }
            }
        });
    }

    fn check_input(&self, cx: &mut Context<Self>) {
        let Stage::Live(device, _) = &self.stage else {
            return;
        };
        let udid = device.udid.clone();
        let asked = udid.clone();
        let taken = cx.background_spawn(async move {
            developer_dir().is_ok_and(|dir| device::input_taken(&dir, &asked))
        });
        cx.spawn(async move |this, cx| {
            let taken = taken.await;
            let _ = this.update(cx, |this, cx| {
                if matches!(&this.stage, Stage::Live(device, _) if device.udid == udid) {
                    this.taken = taken;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Gets the input back from DeviceHub; the device's open apps close.
    fn take_control(&mut self, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let Stage::Live(device, _) = &self.stage else {
            return Task::ready(Ok(()));
        };
        let udid = device.udid.clone();
        let took = cx.background_spawn(async move { device::take_input(&developer_dir()?, &udid) });
        cx.spawn(async move |this, cx| {
            let took = took.await;
            let _ = this.update(cx, |this, cx| match &took {
                Ok(()) => {
                    this.taken = false;
                    cx.notify();
                }
                Err(error) => this.fail(error.clone(), cx),
            });
            took
        })
    }

    /// The point of the picture under a window position, as fractions of it.
    fn at(&self, position: Point<Pixels>) -> (f64, f64) {
        let picture = self.picture.get();
        let offset = position - picture.origin;
        (
            f64::from(offset.x / picture.size.width.max(px(1.0))),
            f64::from(offset.y / picture.size.height.max(px(1.0))),
        )
    }

    fn touch(&self, phase: Phase, at: (f64, f64)) {
        if let Some(screen) = self.screen() {
            screen.touch(phase, at);
        }
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if !self.picture.get().contains(&event.position) {
            return;
        }
        self.end_scroll();
        self.touching = true;
        self.touch(Phase::Down, self.at(event.position));
    }

    /// A trackpad or wheel scroll, as a finger dragging what is under it.
    fn scrolled(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        if self.touching || self.screen().is_none() {
            return;
        }
        let (delta, wheel) = match event.delta {
            ScrollDelta::Pixels(delta) => (delta, false),
            ScrollDelta::Lines(lines) => (lines.map(|n| px(n * 20.0)), true),
        };
        match event.touch_phase {
            TouchPhase::Started => self.trackpad = true,
            TouchPhase::Ended | TouchPhase::Cancelled => {
                self.trackpad = false;
                self.end_scroll();
                return;
            }
            TouchPhase::Moved => {}
        }
        if !wheel && !self.trackpad || delta == Point::default() {
            return;
        }
        let picture = self.picture.get().size;
        let mut touch = match self.scroll.take() {
            Some(touch) => touch,
            None if self.picture.get().contains(&event.position) => {
                // Clear of the edges, where iOS has gestures of its own.
                let (x, y) = self.at(event.position);
                let from = (x.clamp(0.1, 0.9), y.clamp(0.1, 0.9));
                self.touch(Phase::Down, from);
                ScrollTouch { from, at: from }
            }
            None => return,
        };
        touch.at.0 += f64::from(delta.x / picture.width.max(px(1.0)));
        touch.at.1 += f64::from(delta.y / picture.height.max(px(1.0)));
        self.touch(Phase::Moved, touch.at);
        // Out of screen: the finger lifts, and the next move sets it down anew.
        let inside = |v: f64| (0.03..=0.97).contains(&v);
        if !inside(touch.at.0) || !inside(touch.at.1) {
            self.touch(Phase::Up, touch.at);
            self.touch(Phase::Down, touch.from);
            touch.at = touch.from;
        }
        self.scroll = Some(touch);
        if wheel {
            self.lift = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(WHEEL_LIFT).await;
                let _ = this.update(cx, |this, _| this.end_scroll());
            });
        }
    }

    fn end_scroll(&mut self) {
        if let Some(touch) = self.scroll.take() {
            self.touch(Phase::Up, touch.at);
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        let Some(screen) = self.screen() else {
            return;
        };
        if stroke.modifiers.platform {
            // ⌘ chords stay the app's; ⌘V brings the Mac's clipboard along.
            if stroke.key == "v" && stroke.modifiers.number_of_modifiers() == 1 {
                self.paste(cx);
                cx.stop_propagation();
            }
            return;
        }
        let Some(usage) = device::key_usage(&stroke.key) else {
            return;
        };
        cx.stop_propagation();
        // iOS repeats a held key itself.
        if event.is_held {
            return;
        }
        for (held, usage) in self.modifier_changes(stroke.modifiers) {
            screen.key(usage, held);
        }
        // A key whose release never came would swallow this press.
        screen.key(usage, false);
        screen.key(usage, true);
        self.modifiers = held(stroke.modifiers);
        if !self.keys.contains(&usage) {
            self.keys.push(usage);
        }
    }

    fn key_up(&mut self, event: &KeyUpEvent) {
        if let Some(usage) = device::key_usage(&event.keystroke.key)
            && let Some(ix) = self.keys.iter().position(|key| *key == usage)
        {
            self.keys.swap_remove(ix);
            if let Some(screen) = self.screen() {
                screen.key(usage, false);
            }
        }
    }

    fn modifier_changes(&self, now: Modifiers) -> Vec<(bool, u32)> {
        let now = held(now);
        (0..3)
            .filter(|&i| now[i] != self.modifiers[i])
            .map(|i| (now[i], device::MODIFIERS[i]))
            .collect()
    }

    fn sync_modifiers(&mut self, now: Modifiers) {
        if let Some(screen) = self.screen() {
            for (held, usage) in self.modifier_changes(now) {
                screen.key(usage, held);
            }
            self.modifiers = held(now);
        }
    }

    /// Nothing stays pressed on the device once the tab loses the keyboard.
    fn release_keys(&mut self) {
        self.sync_modifiers(Modifiers::default());
        for usage in std::mem::take(&mut self.keys) {
            if let Some(screen) = self.screen() {
                screen.key(usage, false);
            }
        }
    }

    /// The Mac's clipboard goes to the device's, and ⌘V is pressed there.
    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        let entered = self.enter(text, cx);
        cx.spawn(async move |this, cx| {
            if let Err(error) = entered.await {
                let _ = this.update(cx, |this, cx| this.fail(error, cx));
            }
        })
        .detach();
    }

    /// Puts `text` on the device's clipboard, and presses ⌘V there.
    fn enter(&self, text: String, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let Stage::Live(device, _) = &self.stage else {
            return Task::ready(Ok(()));
        };
        let udid = device.udid.clone();
        let copied = cx.background_spawn({
            let udid = udid.clone();
            async move { device::set_clipboard(&developer_dir()?, &udid, &text) }
        });
        cx.spawn(async move |this, cx| {
            copied.await?;
            let _ = this.update(cx, |this, _| match &this.stage {
                Stage::Live(device, screen) if device.udid == udid => {
                    let (command, v) = (device::MODIFIERS[3], 0x19);
                    for (usage, down) in [(command, true), (v, true), (v, false), (command, false)] {
                        screen.key(usage, down);
                    }
                }
                _ => {}
            });
            Ok(())
        })
    }

    fn rotate(&mut self, cx: &mut Context<Self>) {
        let Stage::Live(device, screen) = &self.stage else {
            return;
        };
        let udid = device.udid.clone();
        let turn = self.held.unwrap_or(screen.turn()).left();
        self.held = Some(turn);
        self.notice = None;
        let turned = cx.background_spawn(async move { device::rotate(&developer_dir()?, &udid, turn) });
        cx.spawn(async move |this, cx| {
            if let Err(error) = turned.await {
                let _ = this.update(cx, |this, cx| {
                    this.fail(format!("The simulator didn't rotate: {error}"), cx)
                });
            }
        })
        .detach();
    }

    fn fail(&mut self, error: String, cx: &mut Context<Self>) {
        self.notice = Some(error);
        cx.notify();
    }

    fn toolbar(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let button = |id: &'static str, label: &'static str, glyph: &'static str| {
            crate::files::toolbar_button(id, label).child(
                icons::icon(glyph)
                    .size(px(surface_chrome::ICON_SIZE))
                    .text_color(theme.text_muted),
            )
        };
        let device = match &self.stage {
            Stage::Choosing => None,
            Stage::Starting(device) | Stage::Live(device, _) => Some(device),
        };
        surface_chrome::toolbar(theme)
            .when(device.is_some(), |el| {
                el.child(
                    button("simulator-devices", "All simulators", icons::ARROW_LEFT)
                        .on_click(cx.listener(|this, _, _, cx| this.choose(None, cx))),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(4.0))
                    .truncate()
                    .text_size(px(12.5))
                    .text_color(theme.text_muted)
                    .child(match device {
                        Some(device) => format!("{} · {}", device.name, device.runtime),
                        None => "Simulators".into(),
                    }),
            )
            .when(device.is_none(), |el| {
                el.child(
                    button("simulator-refresh", "Refresh", icons::REFRESH)
                        .on_click(cx.listener(|this, _, _, cx| this.choose(None, cx))),
                )
            })
            .when(self.screen().is_some(), |el| {
                let press = |button: Button| {
                    cx.listener(move |this, _: &gpui::ClickEvent, _, _| {
                        if let Some(screen) = this.screen() {
                            screen.press(button);
                        }
                    })
                };
                el.child(button("simulator-home", "Home", icons::HOME).on_click(press(Button::Home)))
                    .child(button("simulator-lock", "Lock", icons::LOCK).on_click(press(Button::Lock)))
                    .child(
                        button("simulator-rotate", "Rotate left", icons::RESTART)
                            .on_click(cx.listener(|this, _, _, cx| this.rotate(cx))),
                    )
            })
    }

    fn device_list(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(devices) = &self.devices else {
            return centered().child(crate::loaders::ring_spinner("simulator-list", 16.0, theme.text_muted)).into_any_element();
        };
        if devices.is_empty() && self.notice.is_none() {
            return centered()
                .p(px(24.0))
                .text_size(crate::typography::ui_rems(13.0))
                .text_color(theme.text_muted)
                .child("No iOS simulators yet. Add one in Xcode, under Window → Devices and Simulators.")
                .into_any_element();
        }
        let rows = devices.iter().enumerate().map(|(ix, device)| {
            let chosen = device.clone();
            crate::popover::menu_row(theme, false, format!("simulator-device-{ix}"))
                .id(("simulator-device", ix))
                .role(gpui::Role::Button)
                .aria_label(format!("{}, {}", device.name, device.runtime))
                .on_click(cx.listener(move |this, _, window, cx| {
                    window.focus(&this.focus, cx);
                    this.open(chosen.clone(), cx);
                }))
                .child(icons::icon(icons::SMARTPHONE).size(px(14.0)).flex_none().text_color(theme.text_muted))
                .child(div().flex_1().min_w_0().truncate().child(device.name.clone()))
                .when(device.booted, |el| {
                    el.child(div().flex_none().text_color(theme.success).child("Running"))
                })
                .child(div().flex_none().text_color(theme.text_faint).child(device.runtime.clone()))
        });
        div()
            .id("simulator-devices-list")
            .size_full()
            .overflow_y_scroll()
            .p(px(8.0))
            .children(rows)
            .into_any_element()
    }

    fn live(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Stage::Live(_, screen) = &mut self.stage else {
            return div().into_any_element();
        };
        let frame = match screen.frame() {
            Ok(Some(frame)) => frame,
            Ok(None) => return div().size_full().into_any_element(),
            Err(error) => {
                return centered().p(px(24.0)).child(error).into_any_element();
            }
        };
        let pixels = size(frame.get_width() as f32, frame.get_height() as f32);
        let natural = pixels.map(|side| px(side / window.scale_factor()));
        let radius = corner_radius(pixels);
        let (picture, view) = (self.picture.clone(), cx.weak_entity());
        div()
            .id("simulator-screen")
            .debug_selector(|| "simulator-screen".into())
            .size_full()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_scroll_wheel(cx.listener(|this, event, _, cx| this.scrolled(event, cx)))
            .child(
                gpui::canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let shown = fit(bounds, natural);
                        picture.set(shown);
                        let corners = Corners::all(shown.size.width.min(shown.size.height) * radius);
                        window.paint_surface(shown, corners, frame);
                        // A drag goes on past the picture and the pane.
                        let moved = view.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                            if phase.bubble() {
                                let _ = moved.update(cx, |this, _| {
                                    if this.touching {
                                        this.touch(Phase::Moved, this.at(event.position));
                                    }
                                });
                            }
                        });
                        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                            if phase.bubble() && event.button == MouseButton::Left {
                                let _ = view.update(cx, |this, _| {
                                    if std::mem::take(&mut this.touching) {
                                        this.touch(Phase::Up, this.at(event.position));
                                    }
                                });
                            }
                        });
                    },
                )
                .size_full(),
            )
            .into_any_element()
    }
}

impl Render for SimulatorSurface {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        let body = match &self.stage {
            Stage::Choosing => self.device_list(&theme, cx),
            Stage::Starting(device) => centered()
                .flex_col()
                .gap(px(12.0))
                .text_size(crate::typography::ui_rems(13.0))
                .text_color(theme.text_muted)
                .child(crate::loaders::ring_spinner("simulator-start", 16.0, theme.text_muted))
                .child(format!("Starting {}…", device.name))
                .into_any_element(),
            Stage::Live(..) => self.live(window, cx),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event, _, cx| this.key_down(event, cx)))
            .on_key_up(cx.listener(|this, event, _, _| this.key_up(event)))
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _, _| {
                // macOS keeps back the releases of keys let go under ⌘.
                if event.modifiers.platform {
                    this.release_keys();
                }
                this.sync_modifiers(event.modifiers)
            }))
            .on_action(cx.listener(|this, _: &crate::composer::Paste, _, cx| this.paste(cx)))
            .child(self.toolbar(&theme, cx))
            .children(self.notice.clone().map(|notice| {
                div()
                    .flex_none()
                    .px(px(12.0))
                    .py(px(8.0))
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(theme.text_muted)
                    .child(notice)
            }))
            .when(self.taken, |el| {
                el.child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(12.0))
                        .py(px(8.0))
                        .text_size(crate::typography::ui_rems(12.0))
                        .text_color(theme.text_muted)
                        .child(div().flex_1().min_w_0().child(
                            "Xcode's DeviceHub controls this simulator, so clicks and keys may not reach it from here. Taking control closes its open apps.",
                        ))
                        .child(
                            text_action(&theme, ActionTone::Filled, "Take Control")
                                .id("simulator-take-control")
                                .flex_none()
                                .role(gpui::Role::Button)
                                .on_click(cx.listener(|this, _, _, cx| this.take_control(cx).detach())),
                        ),
                )
            })
            .child(div().flex_1().min_h_0().p(px(12.0)).child(body))
    }
}

fn centered() -> gpui::Div {
    div().size_full().flex().items_center().justify_center()
}

fn developer_dir() -> Result<PathBuf, String> {
    device::developer_dir().ok_or_else(|| "Simulators need Xcode, which isn't installed.".into())
}

async fn start(device: &Device, cx: &gpui::AsyncApp) -> Result<Screen, String> {
    let dir = developer_dir()?;
    if !device.booted {
        let (dir, udid) = (dir.clone(), device.udid.clone());
        cx.background_spawn(async move { device::boot(&dir, &udid) })
            .await
            .map_err(|error| format!("{} didn't start: {error}", device.name))?;
    }
    let since = Instant::now();
    while since.elapsed() < BOOT_LIMIT {
        let (dir, udid) = (dir.clone(), device.udid.clone());
        if let Some(screen) = cx.background_spawn(async move { Screen::attach(&dir, &udid) }).await? {
            return Ok(screen);
        }
        cx.background_executor().timer(Duration::from_millis(300)).await;
    }
    Err(format!("{} started, but its screen never appeared.", device.name))
}

fn held(modifiers: Modifiers) -> [bool; 3] {
    [modifiers.control, modifiers.shift, modifiers.alt]
}

/// `natural` centred in `bounds`, shrunk to fit but never blown up.
fn fit(bounds: Bounds<Pixels>, natural: Size<Pixels>) -> Bounds<Pixels> {
    let scale = (bounds.size.width / natural.width)
        .min(bounds.size.height / natural.height)
        .clamp(0.0, 1.0);
    let shown = natural.map(|side| side * scale);
    let origin = bounds.origin
        + point((bounds.size.width - shown.width) / 2.0, (bounds.size.height - shown.height) / 2.0);
    Bounds { origin, size: shown }
}

/// The glass's corner radius, as a share of the short side: iPhones with a
/// home button are square and no longer than 16:9, iPads are squarer still.
// ponytail: one radius per family; the exact mask is in each device type's
// profile, if a model ever looks wrong.
fn corner_radius(pixels: Size<f32>) -> f32 {
    let (short, long) = (pixels.width.min(pixels.height), pixels.width.max(pixels.height));
    match long / short.max(1.0) {
        ratio if ratio > 1.9 => 0.14,
        ratio if ratio > 1.6 => 0.0,
        _ => 0.022,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picture_fits_centred_and_is_never_blown_up() {
        let pane = Bounds { origin: point(px(10.0), px(20.0)), size: size(px(400.0), px(400.0)) };
        let tall = fit(pane, size(px(400.0), px(800.0)));
        assert_eq!(tall.origin, point(px(110.0), px(20.0)));
        assert_eq!(tall.size, size(px(200.0), px(400.0)));
        let small = fit(pane, size(px(100.0), px(200.0)));
        assert_eq!(small.origin, point(px(160.0), px(120.0)));
        assert_eq!(small.size, size(px(100.0), px(200.0)));
    }
}
