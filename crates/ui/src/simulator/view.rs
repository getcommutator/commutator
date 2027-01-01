//! The simulator tab: a list of the installed devices, then the chosen one, in
//! 3D or from the front, with its controls beside it.

pub mod agent;
mod tools;

use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use core_video::pixel_buffer::CVPixelBuffer;

use gpui::{
    AnyElement, App, Bounds, Context, Corners, CursorStyle, FocusHandle, Focusable, HitboxBehavior,
    IntoElement, KeyDownEvent, KeyUpEvent, Modifiers, ModifiersChangedEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, ScrollDelta,
    ScrollWheelEvent, SharedString, Subscription, Task, TouchPhase, Window, div, prelude::*, px,
};

use super::{
    TitleChanged,
    body::{Hit, Pose},
    device::{self, Button, Device, Phase, Screen, Turn},
    model,
    motion::Motion,
    scene::{Color, Scene},
};
use crate::{
    icons,
    popover::{self, Popup},
    surface_chrome,
    theme::Theme,
};

/// How long a device may take from `simctl boot` to its first picture; the
/// first boot after installing a runtime takes minutes on a busy Mac.
const BOOT_LIMIT: Duration = Duration::from_secs(300);
/// How long a running device's screen waits for its input to be ours: on a busy
/// Mac a command inside the device may hang for minutes. It then goes on alone.
const INPUT_LIMIT: Duration = Duration::from_secs(8);
/// A mouse wheel has no end: the finger lifts when it has been still this long.
const WHEEL_LIFT: Duration = Duration::from_millis(150);
/// A touch may begin this far past the screen's edge, where iOS's own swipes do.
const EDGE: f64 = 0.03;

/// The view last chosen, for the next device.
// ponytail: until the app quits; a setting, if anyone misses it after that.
static FLAT: AtomicBool = AtomicBool::new(false);

/// Whether this Mac has simulators to show.
pub fn available() -> bool {
    device::developer_dir().is_some()
}

enum Stage {
    Choosing,
    Starting(Device),
    Live(Device, Screen, Box<Scene>),
}

/// What the pressed mouse has hold of.
#[derive(Clone, Copy)]
enum Grip {
    Touch,
    /// The device, to turn it; the pointer was last here.
    Turn(Point<Pixels>),
    /// A physical button, by its place among the body's.
    Key(usize),
}

/// Everything the drawn device depends on but its screen.
#[derive(Clone, Copy, PartialEq)]
struct Look {
    pose: Pose,
    view: (f32, f32),
    size: (usize, usize),
    background: Color,
    pressed: Option<usize>,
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
    /// Where the device was last painted.
    area: Bounds<Pixels>,
    motion: Motion,
    /// When the motion last went on.
    moved: Instant,
    /// The device as last drawn.
    drawn: Option<(Look, CVPixelBuffer)>,
    /// The screen has changed since.
    fresh: bool,
    grip: Option<Grip>,
    /// The physical button under the pointer.
    hovered: Option<usize>,
    /// The rail's "More", and where it opened.
    menu: Popup<Point<Pixels>>,
    tools: tools::Tools,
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
    /// The tab's width, as last laid out.
    width: Pixels,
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
            area: Bounds::default(),
            motion: Motion::new(FLAT.load(Ordering::Relaxed)),
            moved: Instant::now(),
            drawn: None,
            fresh: true,
            grip: None,
            hovered: None,
            menu: Popup::default(),
            tools: tools::Tools::new(cx),
            scroll: None,
            trackpad: false,
            keys: Vec::new(),
            modifiers: [false; 3],
            held: None,
            work: Task::ready(()),
            lift: Task::ready(()),
            width: px(0.0),
            _blur: blur,
        };
        this.choose(None, cx);
        this
    }

    pub fn title(&self) -> SharedString {
        match &self.stage {
            Stage::Choosing => "Simulator".into(),
            Stage::Starting(device) | Stage::Live(device, ..) => device.name.clone().into(),
        }
    }

    fn screen(&self) -> Option<&Screen> {
        match &self.stage {
            Stage::Live(_, screen, _) => Some(screen),
            _ => None,
        }
    }

    fn set_stage(&mut self, stage: Stage, cx: &mut Context<Self>) {
        self.release_keys();
        self.release_grip(None);
        self.scroll = None;
        self.held = None;
        self.hovered = None;
        self.drawn = None;
        self.motion = Motion::new(FLAT.load(Ordering::Relaxed));
        self.moved = Instant::now();
        self.menu = Popup::default();
        self.tools.forget();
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
                Ok((screen, scene)) => {
                    let changes = screen.changes();
                    let live = this.update(cx, |this, cx| {
                        this.set_stage(Stage::Live(device.clone(), screen, Box::new(scene)), cx);
                        this.load_tools(cx);
                        this.dress(cx);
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
                        let shown = this.update(cx, |this, cx| {
                            this.fresh = true;
                            cx.notify();
                        });
                        if shown.is_err() {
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

    /// Has Apple's model of the device take the place of ours, once this Mac has
    /// it. Without one, ours stays.
    fn dress(&self, cx: &mut Context<Self>) {
        let Stage::Live(device, screen, _) = &self.stage else {
            return;
        };
        let Some(source) = model::of(&screen.body().kind) else {
            return;
        };
        let (udid, body) = (device.udid.clone(), screen.body().clone());
        let made = cx.background_spawn(async move {
            if !source.here() {
                source.fetch()?;
            }
            Scene::new(body, Some(source))
        });
        cx.spawn(async move |this, cx| {
            let made = made.await;
            let _ = this.update(cx, |this, cx| match (&mut this.stage, made) {
                (Stage::Live(device, _, scene), Ok(made)) if device.udid == udid => {
                    **scene = made;
                    this.fresh = true;
                    cx.notify();
                }
                (_, Err(error)) => tracing::warn!("Apple's model of the simulator: {error}"),
                _ => {}
            });
        })
        .detach();
    }

    /// The point of the view under a window position, and the view's size.
    fn aim(&self, position: Point<Pixels>) -> ((f32, f32), (f32, f32)) {
        let at = position - self.area.origin;
        ((at.x.into(), at.y.into()), view_size(self.area))
    }

    /// The part of the device under a window position.
    fn under(&self, position: Point<Pixels>) -> Option<Hit> {
        let (at, view) = self.aim(position);
        let screen = self.screen().filter(|_| self.area.contains(&position))?;
        screen.body().hit(self.motion.pose(), view, at)
    }

    /// The point of the upright picture under a window position, as fractions
    /// of it, be it past the picture's edge.
    fn at(&self, position: Point<Pixels>) -> Option<(f64, f64)> {
        let (at, view) = self.aim(position);
        let screen = self.screen()?;
        let at = screen.body().on_screen(self.motion.pose(), view, at)?;
        Some(screen.turn().upright(at))
    }

    fn touch(&self, phase: Phase, at: (f64, f64)) {
        if let Some(screen) = self.screen() {
            screen.touch(phase, at);
        }
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.end_scroll();
        let hit = self.under(event.position);
        let touched = self.at(event.position).filter(|(x, y)| {
            let near = -EDGE..=1.0 + EDGE;
            match hit {
                Some(Hit::Screen(_)) => true,
                Some(Hit::Body) => near.contains(x) && near.contains(y),
                _ => false,
            }
        });
        let turns = !self.motion.flat;
        self.grip = match (hit, touched) {
            _ if turns && event.modifiers.alt => Some(Grip::Turn(event.position)),
            (Some(Hit::Key(ix)), _) => {
                self.hold(ix, true);
                Some(Grip::Key(ix))
            }
            (_, Some(at)) => {
                self.touch(Phase::Down, at);
                Some(Grip::Touch)
            }
            _ if turns && event.click_count == 2 => {
                self.motion.settle();
                None
            }
            _ => turns.then_some(Grip::Turn(event.position)),
        };
        cx.notify();
    }

    fn mouse_moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        match self.grip {
            Some(Grip::Touch) => {
                if let Some(at) = self.at(event.position) {
                    self.touch(Phase::Moved, at);
                }
            }
            Some(Grip::Turn(from)) => {
                let by = event.position - from;
                self.motion.drag((by.x.into(), by.y.into()));
                self.grip = Some(Grip::Turn(event.position));
                cx.notify();
            }
            Some(Grip::Key(_)) => {}
            None => {
                let hovered = match self.under(event.position) {
                    Some(Hit::Key(ix)) => Some(ix),
                    _ => None,
                };
                if std::mem::replace(&mut self.hovered, hovered) != hovered {
                    cx.notify();
                }
            }
        }
    }

    /// Lets go of what the mouse held; `at` is where, if anywhere.
    fn release_grip(&mut self, at: Option<Point<Pixels>>) -> bool {
        let grip = self.grip.take();
        match grip {
            Some(Grip::Touch) => {
                let at = at.and_then(|at| self.at(at)).unwrap_or((0.5, 0.5));
                self.touch(Phase::Up, at);
            }
            Some(Grip::Turn(_)) => self.motion.let_go(),
            Some(Grip::Key(ix)) => self.hold(ix, false),
            None => {}
        }
        grip.is_some()
    }

    fn hold(&self, key: usize, down: bool) {
        if let Some(screen) = self.screen()
            && let Some(key) = screen.body().keys.get(key)
        {
            screen.hold(key.sends, down);
        }
    }

    /// A trackpad or wheel scroll, as a finger dragging what is under it.
    fn scrolled(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let Some(screen) = self.screen().filter(|_| self.grip.is_none()) else {
            return;
        };
        let size = screen.body().shown(self.motion.pose(), view_size(self.area));
        let (delta, wheel) = match event.delta {
            ScrollDelta::Pixels(delta) => (delta, false),
            ScrollDelta::Lines(lines) => (lines.map(|n| px(n * 20.0)), true),
        };
        let over = matches!(self.under(event.position), Some(Hit::Screen(_)));
        if self.scroll.is_none() && !over {
            // Beside the screen it turns the device.
            if !self.motion.flat && event.touch_phase == TouchPhase::Moved {
                self.motion.drag((delta.x.into(), delta.y.into()));
                self.motion.let_go();
                cx.notify();
            }
            return;
        }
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
        let mut touch = match self.scroll.take() {
            Some(touch) => touch,
            None => {
                let Some((x, y)) = self.at(event.position) else {
                    return;
                };
                // Clear of the edges, where iOS has gestures of its own.
                let from = (x.clamp(0.1, 0.9), y.clamp(0.1, 0.9));
                self.touch(Phase::Down, from);
                ScrollTouch { from, at: from }
            }
        };
        touch.at.0 += f64::from(f32::from(delta.x) / size.0);
        touch.at.1 += f64::from(f32::from(delta.y) / size.1);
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
        let Some(device) = self.live_device() else {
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
                Stage::Live(device, screen, _) if device.udid == udid => {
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
        let Stage::Live(device, screen, _) = &self.stage else {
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

    fn live_device(&self) -> Option<&Device> {
        match &self.stage {
            Stage::Live(device, ..) => Some(device),
            _ => None,
        }
    }

    fn set_flat(&mut self, flat: bool, cx: &mut Context<Self>) {
        FLAT.store(flat, Ordering::Relaxed);
        self.motion.flat = flat;
        self.motion.settle();
        cx.notify();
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
            Stage::Starting(device) | Stage::Live(device, ..) => Some(device),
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
        let row = |ix: usize, device: &Device| {
            let chosen = device.clone();
            crate::popover::menu_row(theme, false, format!("simulator-device-{ix}"))
                .id(("simulator-device", ix))
                .role(gpui::Role::Button)
                .aria_label(format!("{}, {}", device.name, device.runtime))
                .on_click(cx.listener(move |this, _, window, cx| {
                    window.focus(&this.focus, cx);
                    this.open(chosen.clone(), cx);
                }))
                .py(px(8.0))
                .child(icons::icon(icons::SMARTPHONE).size(px(15.0)).flex_none().text_color(theme.text_muted))
                .child(div().flex_1().min_w_0().truncate().child(device.name.clone()))
                .when(device.booted, |el| el.child(div().size(px(7.0)).flex_none().rounded_full().bg(theme.success)))
                .child(
                    div()
                        .flex_none()
                        .text_size(crate::typography::ui_rems(12.0))
                        .text_color(theme.text_faint)
                        .child(device.runtime.clone()),
                )
        };
        let tablet = |device: &Device| device.name.contains("iPad");
        let groups: [(&str, &dyn Fn(&Device) -> bool); 3] = [
            ("Running", &|device| device.booted),
            ("iPhone", &|device| !device.booted && !tablet(device)),
            ("iPad", &|device| !device.booted && tablet(device)),
        ];
        let groups = groups.into_iter().filter_map(|(name, has)| {
            let rows: Vec<_> =
                devices.iter().enumerate().filter(|(_, device)| has(device)).map(|(ix, device)| row(ix, device)).collect();
            (!rows.is_empty()).then(|| {
                div().pb(px(14.0)).flex().flex_col().child(crate::settings::widgets::section_label(theme, name).pb(px(4.0))).children(rows)
            })
        });
        div()
            .id("simulator-devices-list")
            .size_full()
            .overflow_y_scroll()
            .children(groups)
            .into_any_element()
    }

    /// Draws the device into `bounds`, anew only if it looks different.
    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.area = bounds;
        let time = self.moved.elapsed().as_secs_f32();
        self.moved = Instant::now();
        let touching = matches!(self.grip, Some(Grip::Touch)) || self.scroll.is_some();
        let Stage::Live(_, screen, scene) = &mut self.stage else {
            return;
        };
        self.motion.roll_to(screen.turn().quarters());
        if crate::motion::reduced_motion(cx) {
            self.motion.jump();
        }
        // Under a finger it keeps still.
        let moving = !touching && self.motion.step(time);
        let view = view_size(bounds);
        let pixels = |side: f32| ((side * window.scale_factor()).round() as usize).max(1);
        let look = Look {
            pose: self.motion.pose(),
            view,
            size: (pixels(view.0), pixels(view.1)),
            background: backdrop(Theme::of(cx)),
            pressed: match self.grip {
                Some(Grip::Key(ix)) => Some(ix),
                _ => None,
            },
        };
        if self.fresh || self.drawn.as_ref().is_none_or(|(drawn, _)| *drawn != look) {
            self.fresh = false;
            let drawn = screen.frame().and_then(|frame| {
                let Some(frame) = frame else { return Ok(None) };
                scene.draw(&frame, look.pose, look.view, look.size, look.background, look.pressed).map(Some)
            });
            match drawn {
                Ok(Some(picture)) => self.drawn = Some((look, picture)),
                // It is shutting down, or its screen is being replaced.
                Ok(None) => {}
                Err(error) => {
                    if self.notice.as_ref() != Some(&error) {
                        self.fail(error, cx);
                    }
                }
            }
        }
        if let Some((_, picture)) = &self.drawn {
            window.paint_surface(bounds, Corners::default(), picture.clone());
        }
        if moving {
            window.request_animation_frame();
        }
    }

    fn live(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity();
        div()
            .id("simulator-screen")
            .debug_selector(|| "simulator-screen".into())
            .size_full()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_scroll_wheel(cx.listener(|this, event, _, cx| this.scrolled(event, cx)))
            .child(
                gpui::canvas(
                    |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                    move |bounds, hitbox, window, cx| {
                        let key = view.update(cx, |this, cx| {
                            this.paint(bounds, window, cx);
                            this.hovered.is_some() || matches!(this.grip, Some(Grip::Key(_)))
                        });
                        if key {
                            window.set_cursor_style(CursorStyle::PointingHand, &hitbox);
                        }
                        // A drag goes on past the device and the pane.
                        let moved = view.downgrade();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                            if phase.bubble() {
                                let _ = moved.update(cx, |this, cx| this.mouse_moved(event, cx));
                            }
                        });
                        let view = view.downgrade();
                        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                            if phase.bubble() && event.button == MouseButton::Left {
                                let _ = view.update(cx, |this, cx| {
                                    if this.release_grip(Some(event.position)) {
                                        cx.notify();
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

    /// The controls beside the device.
    fn rail(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let button = |id: &'static str, label: &'static str, glyph: &'static str, on: bool| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .role(gpui::Role::Button)
                .aria_label(label)
                .size(px(32.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .when(on, |el| el.bg(crate::theme::wash(0.14)))
                .hover(|el| el.bg(crate::theme::wash(if on { 0.18 } else { 0.10 })))
                .active(|el| el.bg(crate::theme::wash(0.20)))
                // The device keeps the keyboard.
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .tooltip(crate::tooltip::text_tooltip_left(label))
                .tooltip_show_delay(Duration::from_millis(350))
                .child(icons::icon(glyph).size(px(16.0)).text_color(if on { theme.text } else { theme.text_muted }))
        };
        let press = |button: Button| {
            cx.listener(move |this, _: &gpui::ClickEvent, _, _| {
                if let Some(screen) = this.screen() {
                    screen.press(button);
                }
            })
        };
        let line = || div().flex_none().h(px(1.0)).w(px(16.0)).my(px(4.0)).bg(crate::theme::hairline(0.12));
        let dark = self.tools.looks.as_ref().is_some_and(|looks| looks.dark);
        let flat = self.motion.flat;
        div().flex_none().h_full().py(px(8.0)).pr(px(10.0)).flex().items_center().child(
            div()
                .id("simulator-rail")
                .max_h_full()
                .overflow_y_scroll()
                .occlude()
                .p(px(5.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(2.0))
                .rounded(px(22.0))
                .border_1()
                .border_color(crate::theme::hairline(0.08))
                .bg(crate::theme::wash(0.05))
                .child(button("simulator-home", "Home", icons::HOME, false).on_click(press(Button::Home)))
                .child(button("simulator-lock", "Lock", icons::LOCK, false).on_click(press(Button::Lock)))
                .child(
                    button("simulator-rotate", "Rotate left", icons::LUCIDE_ROTATE_LEFT, false)
                        .on_click(cx.listener(|this, _, _, cx| this.rotate(cx))),
                )
                .child(line())
                .child(
                    button(
                        "simulator-appearance",
                        if dark { "Light appearance" } else { "Dark appearance" },
                        if dark { icons::SUN } else { icons::MOON },
                        false,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.set_dark(!dark, cx))),
                )
                .child(
                    button("simulator-shot", "Save screenshot", icons::LUCIDE_CAMERA, false)
                        .on_click(cx.listener(|this, _, _, cx| this.save_screenshot(cx))),
                )
                .child(
                    button("simulator-tools", "Device tools", icons::TUNING, self.tools.open)
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_tools(cx))),
                )
                .child(line())
                .child(
                    button("simulator-3d", if flat { "3D view" } else { "Flat view" }, icons::LUCIDE_BOX, !flat)
                        .on_click(cx.listener(move |this, _, _, cx| this.set_flat(!flat, cx))),
                )
                // Always there, so that the others keep their places.
                .child(
                    button("simulator-settle", "Turn back", icons::RESTART, false)
                        .when(self.motion.settled(), |el| el.opacity(0.35).cursor_default())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.motion.settle();
                            cx.notify();
                        })),
                )
                .child(
                    button("simulator-more", "More", icons::MORE_HORIZONTAL, self.menu.is_open()).on_click(cx.listener(
                        |this, event: &gpui::ClickEvent, _, cx| {
                            this.menu.open(event.position());
                            cx.notify();
                        },
                    )),
                ),
        )
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        if self.menu.begin_close() {
            popover::reap_popup(cx, |this: &mut Self| &mut this.menu);
        }
        cx.notify();
    }

    fn rail_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let position = *self.menu.get()?;
        let theme = theme.for_popup();
        let row = |id: &'static str, label: &'static str, glyph: &'static str, color: gpui::Hsla| {
            popover::menu_row(&theme, false, id)
                .id(id)
                .debug_selector(move || id.into())
                .role(gpui::Role::MenuItem)
                .aria_label(label)
                .text_color(color)
                .child(icons::icon(glyph).size(px(14.0)).text_color(color))
                .child(label)
        };
        let card = popover::popover_card(&theme)
            .w(px(190.0))
            .flex()
            .flex_col()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_menu(cx)))
            .child(row("simulator-copy-shot", "Copy screenshot", icons::COPY, theme.text).on_click(cx.listener(
                |this, _, _, cx| {
                    this.close_menu(cx);
                    this.copy_screenshot(cx);
                },
            )))
            .child(popover::menu_separator())
            .child(row("simulator-shutdown", "Shut down", icons::LUCIDE_POWER, theme.danger).on_click(cx.listener(
                |this, _, _, cx| {
                    this.close_menu(cx);
                    // Whatever hangs in the device is not waited for.
                    this.tools.forget();
                    this.command(None, |dir, udid| device::simctl(dir, udid, "shutdown", &[], None).map(drop), cx);
                },
            )));
        Some(popover::menu_at("simulator-rail-menu", position, card.into_any_element(), self.menu.closing_since()))
    }
}

impl Render for SimulatorSurface {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
            Stage::Live(..) => self.live(cx),
        };
        let live = self.screen().is_some();
        div()
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            // The tools' fields keep what is typed into them.
            .on_key_down(cx.listener(|this, event, window, cx| {
                if this.focus.is_focused(window) {
                    this.key_down(event, cx)
                }
            }))
            .on_key_up(cx.listener(|this, event, _, _| this.key_up(event)))
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, window, _| {
                if !this.focus.is_focused(window) {
                    return;
                }
                // macOS keeps back the releases of keys let go under ⌘.
                if event.modifiers.platform {
                    this.release_keys();
                }
                this.sync_modifiers(event.modifiers)
            }))
            .on_action(cx.listener(|this, _: &crate::composer::Paste, window, cx| {
                if this.focus.is_focused(window) {
                    this.paste(cx)
                }
            }))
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
            .child(match live {
                false => div().flex_1().min_h_0().p(px(12.0)).child(body).into_any_element(),
                // The tools go beside the device, or under it in a narrow pane.
                true => {
                    let wide = self.width > px(tools::BESIDE);
                    let (width, this) = (self.width, cx.weak_entity());
                    let [r, g, b] = backdrop(&theme);
                    div()
                        .flex_1()
                        .min_h_0()
                        // The scene's own, which has no transparency.
                        .bg(gpui::Rgba { r, g, b, a: 1.0 })
                        .flex()
                        .when(!wide, |el| el.flex_col())
                        .child(
                            gpui::canvas(
                                move |bounds, window, _| {
                                    if bounds.size.width != width {
                                        window.on_next_frame(move |_, cx| {
                                            let _ = this.update(cx, |this, cx| {
                                                this.width = bounds.size.width;
                                                cx.notify();
                                            });
                                        });
                                    }
                                },
                                |_, _, _, _| (),
                            )
                            .absolute()
                            .size_full(),
                        )
                        .relative()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .min_h_0()
                                .flex()
                                .child(div().flex_1().min_w_0().h_full().child(body))
                                .child(self.rail(&theme, cx)),
                        )
                        .when(self.tools.open, |el| el.child(self.tools_panel(wide, &theme, cx)))
                        .into_any_element()
                }
            })
            .children(self.rail_menu(&theme, cx))
    }
}

fn centered() -> gpui::Div {
    div().size_full().flex().items_center().justify_center()
}

fn developer_dir() -> Result<PathBuf, String> {
    device::developer_dir().ok_or_else(|| "Simulators need Xcode, which isn't installed.".into())
}

async fn start(device: &Device, cx: &gpui::AsyncApp) -> Result<(Screen, Scene), String> {
    let dir = developer_dir()?;
    let (boot_dir, udid) = (dir.clone(), device.udid.clone());
    let booted = cx.background_spawn(async move { device::boot(&boot_dir, &udid) });
    let failed = |error| format!("{} didn't start: {error}", device.name);
    if device.booted {
        let limit = cx.background_executor().timer(INPUT_LIMIT);
        match futures::future::select(booted, limit).await {
            futures::future::Either::Left((booted, _)) => booted.map_err(failed)?,
            futures::future::Either::Right((_, booted)) => booted.detach(),
        }
    } else {
        booted.await.map_err(failed)?;
    }
    let since = Instant::now();
    while since.elapsed() < BOOT_LIMIT {
        let (dir, udid) = (dir.clone(), device.udid.clone());
        let attached = cx.background_spawn(async move {
            let Some(screen) = Screen::attach(&dir, &udid)? else {
                return Ok::<_, String>(None);
            };
            let scene = Scene::new(screen.body().clone(), None)?;
            Ok(Some((screen, scene)))
        });
        if let Some(live) = attached.await? {
            return Ok(live);
        }
        cx.background_executor().timer(Duration::from_millis(300)).await;
    }
    Err(format!("{} started, but its screen never appeared.", device.name))
}

fn held(modifiers: Modifiers) -> [bool; 3] {
    [modifiers.control, modifiers.shift, modifiers.alt]
}

fn view_size(area: Bounds<Pixels>) -> (f32, f32) {
    (f32::from(area.size.width).max(1.0), f32::from(area.size.height).max(1.0))
}

/// What is behind the device: the pane's own color, opaque.
fn backdrop(theme: &Theme) -> Color {
    let color = gpui::Rgba::from(crate::theme::flatten(theme.panel_bg(), theme.surface));
    [color.r, color.g, color.b]
}
