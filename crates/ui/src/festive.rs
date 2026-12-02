//! A garland of blinking bulbs along the window's top edge, hung and taken
//! down with the 🎄 in the chat header (`settings::garland`).
//!
//! The wire is a rope (Verlet nodes under gravity, pinned at the hooks) and
//! each bulb a damped pendulum hanging from it: the pointer brushing past
//! and the window being dragged set both swinging, and they settle with
//! inertia. The garland has no hitbox, so the titlebar under it keeps every
//! click and drag; it only watches the pointer.

use std::time::{Duration, Instant};

use gpui::{
    App, AppContext, BoxShadow, Context, DispatchPhase, Entity, IntoElement, MouseMoveEvent,
    ParentElement, PathBuilder, Pixels, Point, Render, RenderOnce, Styled, Subscription, Task,
    WeakEntity, Window, canvas, div, hsla, point, px,
};

/// Average hook-to-hook width; each span is up to `SPAN_JITTER` wider or
/// narrower, picked per span so a resize keeps the pattern.
const SWAG: f32 = 300.0;
const SPAN_JITTER: f32 = 0.45;
/// How deep an average span hangs; wider spans hang deeper.
const SAG: f32 = 30.0;
const BULB_SPACING: f32 = 30.0;
const BULB_W: f32 = 9.0;
const BULB_H: f32 = 15.0;
const SOCKET_W: f32 = 5.0;
const SOCKET_H: f32 = 5.0;
/// Room for the deepest span, its swing, its bulbs and their glow.
const HEIGHT: f32 = SAG * (1.0 + SPAN_JITTER) + SOCKET_H + BULB_H + 40.0;
/// Green, teal, violet, red, gold, blue, orange.
const HUES: [f32; 7] = [0.36, 0.5, 0.78, 0.99, 0.13, 0.58, 0.07];
const BLINK: Duration = Duration::from_millis(700);
/// The garland sits over the app's own chrome, so it lets some through.
const WIRE_OPACITY: f32 = 0.7;
const BULB_OPACITY: f32 = 0.8;

/// Rope: node spacing, gravity (px/s²), fixed step, velocity kept per step,
/// and length-constraint passes per step.
const NODE_SPACING: f32 = 12.0;
const GRAVITY: f32 = 900.0;
const STEP: f32 = 1.0 / 120.0;
const ROPE_DAMPING: f32 = 0.975;
const ITERATIONS: usize = 12;
/// The pointer drags rope nodes this close along, a share of its travel.
const ROPE_REACH: f32 = 24.0;
const ROPE_PUSH: f32 = 0.03;
/// A window move kicks the rope the other way, a share of the move,
/// capped per kick (px per step).
const WINDOW_INERTIA: f32 = 0.025;
const MAX_KICK: f32 = 1.5;

/// The pointer reaches bulbs whose glass is this close.
const REACH: f32 = 28.0;
/// Bulb swing speed (rad/s) per pixel of pointer travel at point-blank.
const PUSH: f32 = 0.06;
/// Bulb swing (rad/s²) per px/s² its hook accelerates sideways.
const SWAY: f32 = 0.004;
/// Pendulum stiffness (ω² in 1/s²) and damping (1/s).
const STIFFNESS: f32 = 35.0;
const DAMPING: f32 = 3.0;
const MAX_ANGLE: f32 = 0.9;
/// The most a bulb leans at rest (about 14°).
const MAX_TILT: f32 = 0.25;
/// A resize keeps the span count until the average span is this far off
/// [`SWAG`]; meanwhile the wire's length follows the width only partly
/// (`scale^SLACK`), so it sags or tightens.
const RESPAN: f32 = 0.35;
const SLACK: f32 = 0.75;
/// However it is shaken, the garland freezes this long after the last push.
const RESTLESS: Duration = Duration::from_secs(12);

pub fn garland() -> impl IntoElement {
    Garland
}

#[derive(IntoElement)]
struct Garland;

impl RenderOnce for Garland {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Own view so the blink and the physics repaint only the garland.
        let view = window.with_global_id("festive-garland".into(), |id, window| {
            window.with_element_state(id, |previous: Option<Entity<GarlandView>>, window| {
                let view = previous.unwrap_or_else(|| cx.new(|cx| GarlandView::new(window, cx)));
                (view.clone(), view)
            })
        });
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(HEIGHT))
            .child(view.cached(gpui::StyleRefinement::default().size_full()))
    }
}

#[derive(Clone, Copy, Default)]
struct Node {
    pos: (f32, f32),
    prev: (f32, f32),
    pinned: bool,
}

#[derive(Clone, Copy, Default)]
struct Swing {
    angle: f32,
    velocity: f32,
}

/// Where a bulb hangs: `t` of the way along segment `seg`, resting `tilt`
/// radians off plumb (its socket is a little bent).
#[derive(Clone, Copy)]
struct Slot {
    seg: usize,
    t: f32,
    tilt: f32,
}

#[derive(Clone)]
struct Rope {
    width: f32,
    spans: usize,
    nodes: Vec<Node>,
    /// Rest length of the segment from node `i` to `i + 1`.
    rest: Vec<f32>,
    slots: Vec<Slot>,
    swings: Vec<Swing>,
    /// Each bulb's hook position and velocity on the previous step, to feel
    /// its acceleration.
    hooks: Vec<((f32, f32), (f32, f32))>,
}

impl Rope {
    /// The garland at rest across `width`: parabolic spans between hooks.
    fn new(width: f32) -> Self {
        let mut nodes = vec![Node {
            pinned: true,
            ..Node::default()
        }];
        let mut slots = Vec::new();
        let mut left = 0.0;
        let layout = spans(width);
        let span_count = layout.len();
        for span in layout {
            let start = nodes.len() - 1;
            let segments = (span / NODE_SPACING).round().max(6.0) as usize;
            for k in 1..=segments {
                let p = k as f32 / segments as f32;
                let pos = (left + p * span, sag_at(span, p));
                nodes.push(Node {
                    pos,
                    prev: pos,
                    pinned: k == segments,
                });
            }
            let bulbs = (span / BULB_SPACING).round().max(2.0) as usize;
            for slot in 0..bulbs {
                let along = start as f32 + (slot as f32 + 0.5) / bulbs as f32 * segments as f32;
                slots.push(Slot {
                    seg: along.floor() as usize,
                    t: along.fract(),
                    tilt: MAX_TILT * (2.0 * noise(slots.len() as u64, 21) - 1.0),
                });
            }
            left += span;
        }
        let rest = nodes
            .windows(2)
            .map(|pair| distance(pair[0].pos, pair[1].pos))
            .collect();
        let mut rope = Self {
            width,
            spans: span_count,
            nodes,
            rest,
            swings: slots
                .iter()
                .map(|slot| Swing {
                    angle: slot.tilt,
                    velocity: 0.0,
                })
                .collect(),
            hooks: Vec::new(),
            slots,
        };
        rope.hooks = (0..rope.slots.len())
            .map(|ix| (rope.hook(ix), (0.0, 0.0)))
            .collect();
        // Let it sag into its own catenary before it is ever drawn, so the
        // first push doesn't drop the whole garland a few pixels.
        let mut settling = 0.0;
        while rope.simulate(1.0 / 60.0) && settling < 10.0 {
            settling += 1.0 / 60.0;
        }
        rope.freeze();
        rope
    }

    /// The window was resized to `width`. The hooks ride along with the
    /// window's edge while the span count holds: narrowing gives the wire
    /// slack to sag deeper, widening pulls it taut, and the free nodes catch
    /// up with inertia. Only once the spans have stretched or squeezed past
    /// [`RESPAN`] is the garland rehung with the new count, dropping into
    /// place. Whether it rehung.
    fn resize(&mut self, width: f32) -> bool {
        let average = width / self.spans as f32;
        let squeezed = !(SWAG * (1.0 - RESPAN)..=SWAG * (1.0 + RESPAN)).contains(&average);
        if squeezed && spans(width).len() != self.spans {
            *self = Rope::new(width);
            self.kick((0.0, 1.5), |_| 1.0);
            return true;
        }
        let scale = width / self.width;
        for node in self.nodes.iter_mut().filter(|node| node.pinned) {
            node.pos.0 *= scale;
            node.prev.0 = node.pos.0;
        }
        let slack = scale.powf(SLACK);
        for rest in &mut self.rest {
            *rest *= slack;
        }
        self.width = width;
        false
    }

    /// Where bulb `ix` hangs from the wire right now.
    fn hook(&self, ix: usize) -> (f32, f32) {
        let Slot { seg, t, .. } = self.slots[ix];
        let (a, b) = (self.nodes[seg].pos, self.nodes[seg + 1].pos);
        (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
    }

    /// Add `kick` (px per step) to every free node's velocity, scaled by
    /// `weight(node position)`.
    fn kick(&mut self, kick: (f32, f32), weight: impl Fn((f32, f32)) -> f32) {
        for node in self.nodes.iter_mut().filter(|node| !node.pinned) {
            let w = weight(node.pos);
            node.prev.0 -= kick.0 * w;
            node.prev.1 -= kick.1 * w;
        }
    }

    /// Advance `dt` seconds in fixed steps; whether anything still moves.
    fn simulate(&mut self, dt: f32) -> bool {
        let steps = (dt / STEP).ceil().clamp(1.0, 8.0) as usize;
        let mut moving = false;
        for _ in 0..steps {
            moving = self.step();
        }
        moving
    }

    fn step(&mut self) -> bool {
        let mut fastest: f32 = 0.0;
        for node in self.nodes.iter_mut().filter(|node| !node.pinned) {
            let velocity = (
                (node.pos.0 - node.prev.0) * ROPE_DAMPING,
                (node.pos.1 - node.prev.1) * ROPE_DAMPING,
            );
            node.prev = node.pos;
            node.pos.0 += velocity.0;
            node.pos.1 += velocity.1 + GRAVITY * STEP * STEP;
        }
        for _ in 0..ITERATIONS {
            for (ix, &rest) in self.rest.iter().enumerate() {
                let (a, b) = (self.nodes[ix], self.nodes[ix + 1]);
                let (wa, wb) = (f32::from(u8::from(!a.pinned)), f32::from(u8::from(!b.pinned)));
                if wa + wb == 0.0 {
                    continue;
                }
                let delta = (b.pos.0 - a.pos.0, b.pos.1 - a.pos.1);
                let length = distance(a.pos, b.pos).max(1e-4);
                let stretch = (length - rest) / length;
                let (sa, sb) = (stretch * wa / (wa + wb), stretch * wb / (wa + wb));
                self.nodes[ix].pos.0 += delta.0 * sa;
                self.nodes[ix].pos.1 += delta.1 * sa;
                self.nodes[ix + 1].pos.0 -= delta.0 * sb;
                self.nodes[ix + 1].pos.1 -= delta.1 * sb;
            }
        }
        for node in &self.nodes {
            fastest = fastest.max(distance(node.pos, node.prev));
        }
        // Bulbs: pendulums driven by their hook's sideways acceleration.
        for ix in 0..self.slots.len() {
            let hook = self.hook(ix);
            let (last, last_velocity) = self.hooks[ix];
            let velocity = ((hook.0 - last.0) / STEP, (hook.1 - last.1) / STEP);
            let accel = ((velocity.0 - last_velocity.0) / STEP).clamp(-5000.0, 5000.0);
            self.hooks[ix] = (hook, velocity);
            let tilt = self.slots[ix].tilt;
            let swing = &mut self.swings[ix];
            let torque =
                -STIFFNESS * (swing.angle - tilt) - DAMPING * swing.velocity - SWAY * accel;
            swing.velocity = (swing.velocity + torque * STEP).clamp(-8.0, 8.0);
            swing.angle = (swing.angle + swing.velocity * STEP).clamp(-MAX_ANGLE, MAX_ANGLE);
        }
        let bulbs_moving = self.swings.iter().zip(&self.slots).any(|(swing, slot)| {
            (swing.angle - slot.tilt).abs() > 0.002 || swing.velocity.abs() > 0.02
        });
        fastest > 0.005 || bulbs_moving
    }

    /// Stop dead where it hangs, so the next push starts from rest.
    fn freeze(&mut self) {
        for node in &mut self.nodes {
            node.prev = node.pos;
        }
        for (swing, slot) in self.swings.iter_mut().zip(&self.slots) {
            *swing = Swing {
                angle: slot.tilt,
                velocity: 0.0,
            };
        }
        for ix in 0..self.slots.len() {
            self.hooks[ix] = (self.hook(ix), (0.0, 0.0));
        }
    }
}

struct GarlandView {
    blink: u64,
    rope: Rope,
    /// Pointer in garland coordinates while it is over the band.
    pointer: Option<(f32, f32)>,
    /// Last physics frame, while the garland is moving.
    last_frame: Option<Instant>,
    last_push: Instant,
    window_bounds: Option<gpui::Bounds<Pixels>>,
    _clock: Task<()>,
    _bounds: Subscription,
}

impl GarlandView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let clock = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK).await;
                let alive = this.update_in(cx, |view, window, cx| {
                    // Reduced motion holds still; so does a window in the
                    // background when animations pause there.
                    let paused = crate::motion::reduced_motion(cx)
                        || (crate::motion::pause_in_background(cx) && !window.is_window_active());
                    if !paused {
                        view.blink = view.blink.wrapping_add(1);
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        let bounds = cx.observe_window_bounds(window, Self::window_moved);
        Self {
            blink: 0,
            rope: Rope::new(f32::from(window.viewport_size().width)),
            pointer: None,
            last_frame: None,
            last_push: Instant::now(),
            window_bounds: Some(window.bounds()),
            _clock: clock,
            _bounds: bounds,
        }
    }

    /// The garland hangs from the window: dragging it leaves the rope
    /// behind for a moment.
    fn window_moved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let bounds = window.bounds();
        let Some(previous) = self.window_bounds.replace(bounds) else {
            return;
        };
        // A resize (even from the left edge, which moves the origin too) is
        // handled as one in `render`, not as a drag.
        if bounds.size != previous.size {
            return;
        }
        let (origin, previous) = (bounds.origin, previous.origin);
        let moved = (
            f32::from(origin.x - previous.x),
            f32::from(origin.y - previous.y),
        );
        if moved == (0.0, 0.0) || crate::motion::reduced_motion(cx) {
            return;
        }
        let kick = (
            (-moved.0 * WINDOW_INERTIA).clamp(-MAX_KICK, MAX_KICK),
            (-moved.1 * WINDOW_INERTIA).clamp(-MAX_KICK, MAX_KICK),
        );
        self.rope.kick(kick, |_| 1.0);
        self.wake(window, cx);
    }

    fn pointer_moved(&mut self, to: Option<(f32, f32)>, window: &mut Window, cx: &mut Context<Self>) {
        let from = std::mem::replace(&mut self.pointer, to);
        if from.is_none() && to.is_none() {
            return;
        }
        cx.notify();
        let (Some(from), Some(to)) = (from, to) else {
            return;
        };
        if crate::motion::reduced_motion(cx) {
            return;
        }
        let travel = (to.0 - from.0, to.1 - from.1);
        // The pointer drags the wire it passes through…
        let mut pushed = false;
        let near_wire = |pos: (f32, f32)| (1.0 - distance(pos, to) / ROPE_REACH).max(0.0);
        if self.rope.nodes.iter().any(|node| near_wire(node.pos) > 0.0) {
            self.rope
                .kick((travel.0 * ROPE_PUSH, travel.1 * ROPE_PUSH), near_wire);
            pushed = true;
        }
        // …and knocks the bulbs it brushes.
        for ix in 0..self.rope.slots.len() {
            if let Some(kick) = push(self.rope.hook(ix), from, to) {
                let swing = &mut self.rope.swings[ix];
                swing.velocity = (swing.velocity + kick).clamp(-8.0, 8.0);
                pushed = true;
            }
        }
        if pushed {
            self.wake(window, cx);
        }
    }

    fn wake(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.last_push = Instant::now();
        if self.last_frame.is_none() {
            self.last_frame = Some(Instant::now());
            cx.on_next_frame(window, Self::frame);
        }
    }

    fn frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(last) = self.last_frame else {
            return;
        };
        let now = Instant::now();
        let dt = now.duration_since(last).as_secs_f32().min(0.05);
        let moving = self.rope.simulate(dt);
        if moving && now.duration_since(self.last_push) < RESTLESS {
            self.last_frame = Some(now);
            cx.on_next_frame(window, Self::frame);
        } else {
            self.rope.freeze();
            self.last_frame = None;
        }
        cx.notify();
    }
}

fn distance(a: (f32, f32), b: (f32, f32)) -> f32 {
    ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt()
}

/// The swing a pointer moving `from` → `to` gives the bulb hanging at
/// `hook`, if it passes close enough: sideways travel, fading with distance.
fn push(hook: (f32, f32), from: (f32, f32), to: (f32, f32)) -> Option<f32> {
    let glass = (hook.0, hook.1 + SOCKET_H + BULB_H / 2.0);
    let distance = distance(glass, to);
    (distance < REACH).then(|| (to.0 - from.0) * PUSH * (1.0 - distance / REACH))
}

/// Cheap stable noise in 0..1.
fn noise(a: u64, b: u64) -> f32 {
    let mut x = a
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(b.wrapping_mul(0xBF58_476D_1CE4_E5B9));
    x ^= x >> 31;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 29;
    (x % 10_000) as f32 / 10_000.0
}

/// Whether bulb `ix` glows on blink `tick`: about two in three at a time.
fn lit(ix: u64, tick: u64) -> bool {
    noise(ix, tick) > 0.33
}

/// Span widths across `width`: random around [`SWAG`], scaled to fit exactly.
fn spans(width: f32) -> Vec<f32> {
    let mut spans = Vec::new();
    let mut total = 0.0;
    while total < width || spans.is_empty() {
        let span = SWAG * (1.0 + SPAN_JITTER * (2.0 * noise(spans.len() as u64, 9) - 1.0));
        spans.push(span);
        total += span;
    }
    // Drop the overshooting last span when stretching the rest fits better.
    if spans.len() > 1 && total - width > spans[spans.len() - 1] / 2.0 {
        total -= spans.pop().unwrap_or_default();
    }
    let scale = width / total;
    spans.into_iter().map(|span| span * scale).collect()
}

/// Where the wire hangs at rest at `p` (0..1 across a span `span` wide).
fn sag_at(span: f32, p: f32) -> f32 {
    SAG * span / SWAG * 4.0 * p * (1.0 - p)
}

impl Render for GarlandView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = f32::from(window.viewport_size().width);
        if (self.rope.width - width).abs() > 0.5 {
            if crate::motion::reduced_motion(cx) {
                self.rope = Rope::new(width);
            } else {
                self.rope.resize(width);
                self.wake(window, cx);
            }
        }
        let wire: Vec<_> = self.rope.nodes.iter().map(|node| node.pos).collect();
        let bulbs: Vec<_> = (0..self.rope.slots.len())
            .map(|ix| (self.rope.hook(ix), self.rope.swings[ix].angle))
            .collect();
        let (blink, pointer, view) = (self.blink, self.pointer, cx.weak_entity());
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| paint(bounds, blink, &wire, &bulbs, pointer, view, window),
        )
        .size_full()
    }
}

fn paint(
    bounds: gpui::Bounds<Pixels>,
    blink: u64,
    wire: &[(f32, f32)],
    bulbs: &[((f32, f32), f32)],
    pointer: Option<(f32, f32)>,
    view: WeakEntity<GarlandView>,
    window: &mut Window,
) {
    let origin = (f32::from(bounds.left()), f32::from(bounds.top()) + 1.0);
    let at = |(x, y): (f32, f32)| point(px(origin.0 + x), px(origin.1 + y));

    let mut path = PathBuilder::stroke(px(1.3));
    path.move_to(at(wire[0]));
    for &p in &wire[1..] {
        path.line_to(at(p));
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, hsla(0.0, 0.0, 0.06, WIRE_OPACITY));
    }

    for (ix, &(hook, angle)) in bulbs.iter().enumerate() {
        let near = pointer.is_some_and(|p| push(hook, p, p).is_some());
        let glow = if near { 2 } else { u8::from(lit(ix as u64, blink)) };
        paint_bulb(at(hook), angle, ix, glow, window);
    }

    // Watch the pointer without a hitbox, so nothing under the garland
    // loses a click.
    let band = f32::from(bounds.size.height);
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        let p = (
            f32::from(event.position.x) - origin.0,
            f32::from(event.position.y) - origin.1,
        );
        let inside = (p.1 < band).then_some(p);
        view.update(cx, |view, cx| view.pointer_moved(inside, window, cx))
            .ok();
    });
}

/// One bulb hanging from `hook`, tilted `angle` radians (positive swings its
/// glass to the right). `glow`: 0 dark, 1 lit, 2 lit under the pointer.
fn paint_bulb(hook: Point<Pixels>, angle: f32, ix: usize, glow: u8, window: &mut Window) {
    let hue = HUES[ix % HUES.len()];
    let (sin, cos) = angle.sin_cos();
    // Local (across, down) → window: `down` follows the tilted string.
    let place = |across: f32, down: f32| {
        point(
            hook.x + px(across * cos + down * sin),
            hook.y + px(-across * sin + down * cos),
        )
    };
    let polygon = |points: &[(f32, f32)], color: gpui::Hsla, window: &mut Window| {
        let mut path = PathBuilder::fill();
        path.move_to(place(points[0].0, points[0].1));
        for &(across, down) in &points[1..] {
            path.line_to(place(across, down));
        }
        path.close();
        if let Ok(path) = path.build() {
            window.paint_path(path, color.opacity(BULB_OPACITY));
        }
    };
    // A drop: narrow at the socket, round at the bottom.
    let drop = |half_w: f32, half_h: f32, center: f32, steps: usize| -> Vec<(f32, f32)> {
        (0..steps)
            .map(|step| {
                let t = std::f32::consts::TAU * step as f32 / steps as f32;
                let widen = 0.8 + 0.2 * t.sin();
                (half_w * t.cos() * widen, center + half_h * t.sin())
            })
            .collect()
    };
    let glass_center = SOCKET_H + BULB_H / 2.0 - 1.0;

    if glow > 0 {
        let center = place(0.0, glass_center);
        let (spread, blur, alpha) = if glow == 2 {
            (3.0, 16.0, 0.95)
        } else {
            (1.0, 12.0, 0.7)
        };
        window.paint_drop_shadows(
            gpui::Bounds::new(
                point(center.x - px(BULB_W / 2.0), center.y - px(BULB_H / 2.0)),
                gpui::size(px(BULB_W), px(BULB_H)),
            ),
            gpui::Corners::all(px(BULB_W / 2.0)),
            &[BoxShadow {
                color: hsla(hue, 1.0, 0.6, alpha * BULB_OPACITY),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(blur),
                spread_radius: px(spread),
                inset: false,
            }],
        );
    }
    let (body, shine) = match glow {
        0 => (hsla(hue, 0.55, 0.28, 0.95), hsla(hue, 0.5, 0.4, 0.6)),
        1 => (hsla(hue, 0.95, 0.6, 1.0), hsla(hue, 1.0, 0.88, 0.9)),
        _ => (hsla(hue, 1.0, 0.7, 1.0), hsla(hue, 1.0, 0.95, 1.0)),
    };
    polygon(
        &drop(BULB_W / 2.0, BULB_H / 2.0, glass_center, 20),
        body,
        window,
    );
    // A highlight on the glass so it reads round, not flat.
    polygon(
        &drop(1.1, BULB_H * 0.2, glass_center - 1.0, 10)
            .into_iter()
            .map(|(across, down)| (across - BULB_W * 0.2, down))
            .collect::<Vec<_>>(),
        shine,
        window,
    );
    let half = SOCKET_W / 2.0;
    polygon(
        &[(-half, 0.0), (half, 0.0), (half, SOCKET_H), (-half, SOCKET_H)],
        hsla(0.0, 0.0, 0.1, 0.95),
        window,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_vary_and_fill_the_width() {
        for width in [120.0, 900.0, 1440.0, 2560.0] {
            let spans = spans(width);
            assert!((spans.iter().sum::<f32>() - width).abs() < 0.5, "{width}");
        }
        let wide = spans(2560.0);
        let (min, max) = wide
            .iter()
            .fold((f32::MAX, 0.0f32), |(lo, hi), &s| (lo.min(s), hi.max(s)));
        assert!(max - min > 40.0, "{wide:?}");
        assert!(sag_at(400.0, 0.5) > sag_at(200.0, 0.5));
        assert_eq!(sag_at(300.0, 0.0), 0.0);
    }

    /// Run until still (or `limit` seconds); how long it took.
    fn settle(rope: &mut Rope, limit: f32) -> f32 {
        let mut t = 0.0;
        while rope.simulate(1.0 / 60.0) {
            t += 1.0 / 60.0;
            assert!(t < limit, "still moving after {limit}s");
        }
        t
    }

    #[test]
    fn rope_hangs_still_at_rest_and_keeps_its_hooks() {
        let mut rope = Rope::new(1440.0);
        let rest = rope.clone();
        settle(&mut rope, 6.0);
        for (now, then) in rope.nodes.iter().zip(&rest.nodes) {
            assert!(distance(now.pos, then.pos) < 0.5, "{:?} → {:?}", then.pos, now.pos);
            if then.pinned {
                assert_eq!(now.pos, then.pos);
            }
        }
    }

    #[test]
    fn window_drag_swings_the_rope_back_and_it_settles() {
        let mut rope = Rope::new(1440.0);
        settle(&mut rope, 6.0);
        let mid = rope.nodes.len() / 2;
        let before = rope.nodes[mid].pos.0;
        // The window lurches right: the rope lags left, bulbs swing.
        rope.kick((-MAX_KICK, 0.0), |_| 1.0);
        rope.simulate(0.05);
        assert!(rope.nodes[mid].pos.0 < before - 0.2);
        assert!(
            rope.swings
                .iter()
                .zip(&rope.slots)
                .any(|(swing, slot)| (swing.angle - slot.tilt).abs() > 0.001)
        );
        settle(&mut rope, RESTLESS.as_secs_f32());
        // Back at rest, every bulb leans its own way again.
        for (swing, slot) in rope.swings.iter().zip(&rope.slots) {
            assert!((swing.angle - slot.tilt).abs() < 0.01);
        }
        let tilts: Vec<_> = rope.slots.iter().map(|slot| slot.tilt).collect();
        assert!(tilts.iter().any(|&t| t > 0.05) && tilts.iter().any(|&t| t < -0.05));
        assert!(tilts.iter().all(|&t| t.abs() <= MAX_TILT));
    }

    #[test]
    fn resize_sags_the_wire_before_it_rehangs_with_fewer_spans() {
        let mut rope = Rope::new(1200.0);
        let spans = rope.spans;
        let deepest = |rope: &Rope| rope.nodes.iter().map(|node| node.pos.1).fold(0.0, f32::max);
        let before = deepest(&rope);

        // A little narrower: same spans, the hooks ride the edge in, and
        // the wire's slack sags it deeper.
        assert!(!rope.resize(1100.0));
        settle(&mut rope, RESTLESS.as_secs_f32());
        assert_eq!(rope.spans, spans);
        assert!((rope.nodes.last().unwrap().pos.0 - 1100.0).abs() < 0.01);
        assert!(deepest(&rope) > before + 2.0, "{before} → {}", deepest(&rope));

        // Far narrower: rehung with fewer spans.
        assert!(rope.resize(500.0));
        assert!(rope.spans < spans);
        settle(&mut rope, RESTLESS.as_secs_f32());
    }

    #[test]
    fn pointer_swings_nearby_bulbs_their_way() {
        let hook = (100.0, 10.0);
        let glass = 10.0 + SOCKET_H + BULB_H / 2.0;
        assert!(push(hook, (90.0, glass), (110.0, glass)).unwrap() > 0.0);
        assert!(push(hook, (110.0, glass), (90.0, glass)).unwrap() < 0.0);
        assert!(push(hook, (300.0, glass), (320.0, glass)).is_none());
    }

    #[test]
    fn bulbs_blink_unevenly() {
        let lit_now = (0..100).filter(|&ix| lit(ix, 0)).count();
        assert!((50..85).contains(&lit_now), "{lit_now}");
        assert_ne!(
            (0..20).map(|ix| lit(ix, 0)).collect::<Vec<_>>(),
            (0..20).map(|ix| lit(ix, 1)).collect::<Vec<_>>()
        );
    }
}
