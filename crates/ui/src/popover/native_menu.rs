//! A context menu in its own OS window (`WindowKind::AnchoredPopup`), so it can
//! hang past the app window's edges. Where the platform has no native popups
//! (X11, Windows, web) the first open fails once and the caller keeps drawing
//! its in-window [`super::menu_at`].
//!
//! The menu window never takes key: the app window stays active (as under a
//! native menu), so dismissal is the app window's job: a press anywhere in it,
//! or the app losing focus, closes the menu.

use gpui::{
    AnyElement, AnyWindowHandle, App, Bounds, Context, DispatchPhase, MouseDownEvent, Pixels,
    Point, Subscription, WeakEntity, Window, WindowBackgroundAppearance, WindowBounds, WindowKind,
    WindowOptions, canvas, div, point,
    popup::{PopupAnchor, PopupConstraintAdjustment, PopupGravity, PopupOptions},
    prelude::*,
    px, size,
};

use crate::theme::Theme;

/// Builds the menu card from its owner's state; `None` once there's nothing to show.
pub type MenuRender<V> = fn(&mut V, &mut Window, &mut Context<V>) -> Option<AnyElement>;

/// Closes the owner's menu.
pub type MenuDismiss<V> = fn(&mut V, &mut Context<V>);

#[derive(Default)]
pub struct NativeMenu {
    window: Option<AnyWindowHandle>,
    /// Where the open (or opening) window is anchored.
    at: Option<Point<Pixels>>,
    unsupported: bool,
}

impl NativeMenu {
    /// Keep the menu window in step with the owner's menu: `at` is the
    /// window-space point while the menu is open (not closing), `None`
    /// otherwise. Call it from the owner's render and draw what it returns:
    /// `Some` is an invisible layer that dismisses the menu on a press in the
    /// app window; `None` means the platform has no native popups and the
    /// owner draws the menu in-window instead.
    pub fn sync<V: 'static>(
        &mut self,
        at: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<V>,
        slot: fn(&mut V) -> &mut NativeMenu,
        render: MenuRender<V>,
        dismiss: MenuDismiss<V>,
    ) -> Option<AnyElement> {
        if self.unsupported {
            return None;
        }
        if at != self.at {
            // Closed, or reopened elsewhere (a right-click on another row).
            self.close(cx);
        }
        let Some(at) = at else {
            return Some(div().into_any_element());
        };
        if self.at.is_none() {
            self.at = Some(at);
            let parent = window.window_handle();
            // Not mid-render: opening a window draws it.
            cx.defer_in(window, move |owner, _, cx| {
                let menu = slot(owner);
                if menu.at != Some(at) {
                    return;
                }
                let weak = cx.weak_entity();
                let opened = cx.open_window(popup_options(parent, at), |_, cx| {
                    cx.new(|cx| NativeMenuView::new(weak, render, cx))
                });
                let menu = slot(owner);
                match opened {
                    Ok(handle) => menu.window = Some(handle.into()),
                    Err(error) => {
                        tracing::info!("native menu unavailable, drawing in-window: {error:#}");
                        menu.at = None;
                        menu.unsupported = true;
                    }
                }
                cx.notify();
            });
        }
        Some(dismiss_layer(cx.weak_entity(), dismiss))
    }

    fn close(&mut self, cx: &mut App) {
        self.at = None;
        if let Some(handle) = self.window.take() {
            handle
                .update(cx, |_, window, _| window.remove_window())
                .ok();
        }
    }
}

/// Paints nothing; closes the menu on any press in the app window (before the
/// press reaches what's under it, like the in-window menu's outside-click) and
/// when the app window loses focus to another app.
fn dismiss_layer<V: 'static>(owner: WeakEntity<V>, dismiss: MenuDismiss<V>) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |_, _, window, cx| {
            if !window.is_window_active() {
                let owner = owner.clone();
                cx.defer(move |cx| {
                    owner.update(cx, |owner, cx| dismiss(owner, cx)).ok();
                });
                return;
            }
            let owner = owner.clone();
            window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    owner.update(cx, |owner, cx| dismiss(owner, cx)).ok();
                }
            });
        },
    )
    .absolute()
    .size_0()
    .into_any_element()
}

fn popup_options(parent: AnyWindowHandle, at: Point<Pixels>) -> WindowOptions {
    WindowOptions {
        // The size is a placeholder: the view resizes the window to its card,
        // and the platform re-places it then.
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(0.), px(0.)),
            size(px(1.), px(1.)),
        ))),
        titlebar: None,
        focus: false,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        kind: WindowKind::AnchoredPopup(PopupOptions {
            parent,
            anchor_rect: Bounds::new(at, size(px(0.), px(0.))),
            anchor: PopupAnchor::TopLeft,
            gravity: PopupGravity::BottomRight,
            constraint_adjustment: PopupConstraintAdjustment::FLIP_X
                | PopupConstraintAdjustment::FLIP_Y
                | PopupConstraintAdjustment::SLIDE_X
                | PopupConstraintAdjustment::SLIDE_Y,
            offset: point(px(0.), px(0.)),
            grab: false,
        }),
        ..Default::default()
    }
}

struct NativeMenuView<V: 'static> {
    owner: WeakEntity<V>,
    render: MenuRender<V>,
    _observe_owner: Option<Subscription>,
}

impl<V: 'static> NativeMenuView<V> {
    fn new(owner: WeakEntity<V>, render: MenuRender<V>, cx: &mut Context<Self>) -> Self {
        // The card reads the owner's state (hover rows, labels).
        let observe_owner = owner
            .upgrade()
            .map(|entity| cx.observe(&entity, |_, _, cx| cx.notify()));
        Self {
            owner,
            render,
            _observe_owner: observe_owner,
        }
    }
}

impl<V: 'static> Render for NativeMenuView<V> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let render = self.render;
        let card = self
            .owner
            .update(cx, |owner, cx| render(owner, window, cx))
            .ok()
            .flatten();
        let Some(card) = card else {
            return div().into_any_element();
        };
        // Frosted cards are translucent over the app; alone in a transparent
        // window there's nothing behind them, so back them with the opaque bg.
        let backing = gpui::Hsla {
            a: 1.0,
            ..Theme::of(cx).bg
        };
        div()
            .absolute()
            .top_0()
            .left_0()
            .rounded(px(super::CARD_RADIUS))
            .bg(backing)
            .child(card)
            .child(
                // The card sizes itself; the window follows.
                canvas(
                    |_, _, _| (),
                    |bounds, _, window, _| {
                        if bounds.size != window.viewport_size() {
                            window.resize(bounds.size);
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element()
    }
}
