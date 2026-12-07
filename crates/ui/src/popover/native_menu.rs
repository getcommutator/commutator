//! A context menu in its own OS window (`WindowKind::AnchoredPopup`), so it can
//! hang past the app window's edges. Where the platform has no native popups
//! (X11, Windows, web) the first open fails once and the caller keeps drawing
//! its in-window [`super::menu_at`].
//!
//! The menu window never takes key: the window that opened it stays active (as
//! under a native menu), so dismissal is that window's job: a press anywhere in
//! it, or the app losing focus, closes the menu. Listeners in the card get the
//! menu's own window; one that needs the app window goes through
//! [`NativeMenu::run_in_owner`].

use std::{cell::RefCell, rc::Rc};

use gpui::{
    AnyElement, AnyWindowHandle, App, Bounds, Context, DispatchPhase, MouseDownEvent, Pixels,
    Point, WeakEntity, Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions,
    canvas, div, point,
    popup::{PopupAnchor, PopupConstraintAdjustment, PopupGravity, PopupOptions},
    prelude::*,
    px, size,
};

use crate::theme::Theme;

/// Builds the menu card; `None` once there's nothing to show. Called in the
/// menu's own window.
pub type MenuCard = Rc<dyn Fn(&mut Window, &mut App) -> Option<AnyElement>>;

/// Where a menu opens, in the opening window's coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MenuPlace {
    /// A context menu at the pointer: down and right, flipped or slid at the
    /// screen's edges.
    At(Point<Pixels>),
    /// A submenu beside its trigger row: to the right, or the left when the
    /// screen runs out.
    Beside(Bounds<Pixels>),
}

/// Tests and the site's captures read menus from the app window, so they keep
/// them there.
const NATIVE: bool = !cfg!(any(test, feature = "appshots-fixture"));

/// Handle to one menu's window. Clones share it, so a deferred open (or an
/// element without a view) can reach it.
#[derive(Clone)]
pub struct NativeMenu(Rc<RefCell<State>>);

impl Default for NativeMenu {
    fn default() -> Self {
        Self(Rc::new(RefCell::new(State {
            unsupported: !NATIVE,
            ..State::default()
        })))
    }
}

#[derive(Default)]
struct State {
    window: Option<AnyWindowHandle>,
    /// Where the open (or opening) window is anchored.
    place: Option<MenuPlace>,
    /// The window the menu last opened from.
    owner: Option<AnyWindowHandle>,
    unsupported: bool,
}

impl NativeMenu {
    /// Keep the menu window in step with its menu: `place` while the menu is
    /// open (not closing), `None` otherwise. Call it every frame from where
    /// the menu would draw, and draw what it returns: `Some` is an invisible
    /// layer that dismisses the menu on a press in this window; `None` means
    /// the platform has no native popups, so draw the menu in-window instead.
    pub fn sync(
        &self,
        place: Option<MenuPlace>,
        window: &mut Window,
        cx: &mut App,
        card: impl Fn(&mut Window, &mut App) -> Option<AnyElement> + 'static,
        dismiss: impl Fn(&mut App) + 'static,
    ) -> Option<AnyElement> {
        if self.0.borrow().unsupported {
            return None;
        }
        if place != self.0.borrow().place {
            // Closed, or reopened elsewhere (a right-click on another row).
            self.close(cx);
        }
        let Some(place) = place else {
            // Out of flow, like the layer it stands in for.
            return Some(div().absolute().size_0().into_any_element());
        };
        let opening = {
            let mut state = self.0.borrow_mut();
            let opening = state.place.is_none();
            state.place = Some(place);
            state.owner = Some(window.window_handle());
            opening
        };
        if opening {
            let menu = self.clone();
            let owner = window.window_handle();
            let card: MenuCard = Rc::new(card);
            // Not mid-draw: opening a window draws it.
            cx.defer(move |cx| {
                if menu.0.borrow().place != Some(place) {
                    return;
                }
                let opened = cx.open_window(popup_options(owner, place), |_, cx| {
                    cx.new(|_| NativeMenuView { card })
                });
                let mut state = menu.0.borrow_mut();
                match opened {
                    Ok(handle) => state.window = Some(handle.into()),
                    Err(error) => {
                        tracing::info!("native menu unavailable, drawing in-window: {error:#}");
                        state.place = None;
                        state.unsupported = true;
                    }
                }
                drop(state);
                // Falls back in-window, or tidies up a menu closed meanwhile.
                owner.update(cx, |_, window, _| window.refresh()).ok();
            });
        }
        Some(dismiss_layer(Rc::new(dismiss)))
    }

    /// Whether the menu is open (or opening) in its own window.
    pub fn is_active(&self) -> bool {
        self.0.borrow().place.is_some()
    }

    /// Close the window now (a parent menu closing takes its submenus along).
    pub fn close(&self, cx: &mut App) {
        let window = {
            let mut state = self.0.borrow_mut();
            state.place = None;
            state.window.take()
        };
        if let Some(window) = window {
            // Not from inside another window's draw.
            cx.defer(move |cx| {
                window
                    .update(cx, |_, window, _| window.remove_window())
                    .ok();
            });
        }
    }

    /// The open menu's bounds in its owner window's coordinates (`owner` is
    /// that window), once the platform has placed it.
    pub fn bounds_in(&self, owner: &Window, cx: &mut App) -> Option<Bounds<Pixels>> {
        let handle = self.0.borrow().window?;
        let menu = handle.update(cx, |_, window, _| window.bounds()).ok()?;
        let origin = owner.bounds().origin;
        Some(Bounds::new(menu.origin - origin, menu.size))
    }

    /// Run `f` with the window the menu opened from. A native menu's listeners
    /// get the menu's own window, so focus, surfaces and anything else tied to
    /// the app window go through here; in-window, `f` runs at once.
    pub fn run_in_owner<V: 'static>(
        &self,
        this: &mut V,
        window: &mut Window,
        cx: &mut Context<V>,
        f: impl FnOnce(&mut V, &mut Window, &mut Context<V>) + 'static,
    ) {
        let owner = self.0.borrow().owner;
        match owner.filter(|owner| *owner != window.window_handle()) {
            Some(owner) => {
                let entity = cx.entity();
                cx.defer(move |cx| {
                    owner
                        .update(cx, |_, window, cx| {
                            entity.update(cx, |this, cx| f(this, window, cx))
                        })
                        .ok();
                });
            }
            None => f(this, window, cx),
        }
    }
}

/// A card read from `owner`'s state, for [`NativeMenu::sync`].
pub fn entity_card<V: 'static>(
    owner: WeakEntity<V>,
    render: fn(&mut V, &mut Window, &mut Context<V>) -> Option<AnyElement>,
) -> impl Fn(&mut Window, &mut App) -> Option<AnyElement> + 'static {
    move |window, cx| {
        owner
            .update(cx, |owner, cx| render(owner, window, cx))
            .ok()
            .flatten()
    }
}

/// Dismissal through `owner`'s close method, for [`NativeMenu::sync`].
pub fn entity_dismiss<V: 'static>(
    owner: WeakEntity<V>,
    close: fn(&mut V, &mut Context<V>),
) -> impl Fn(&mut App) + 'static {
    move |cx| {
        owner.update(cx, |owner, cx| close(owner, cx)).ok();
    }
}

/// Paints nothing; closes the menu on any press in the window (before the
/// press reaches what's under it, like the in-window menu's outside click)
/// and when the window loses focus to another app.
fn dismiss_layer(dismiss: Rc<dyn Fn(&mut App)>) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |_, _, window, cx| {
            let dismiss = dismiss.clone();
            if !window.is_window_active() {
                cx.defer(move |cx| dismiss(cx));
                return;
            }
            window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    dismiss(cx);
                }
            });
        },
    )
    .absolute()
    .size_0()
    .into_any_element()
}

fn popup_options(parent: AnyWindowHandle, place: MenuPlace) -> WindowOptions {
    let (anchor_rect, anchor, gravity, offset) = match place {
        MenuPlace::At(at) => (
            Bounds::new(at, size(px(0.), px(0.))),
            PopupAnchor::TopLeft,
            PopupGravity::BottomRight,
            point(px(0.), px(0.)),
        ),
        // The in-window nested menu's gap: CARD_INSET + 6 past the row.
        MenuPlace::Beside(row) => (
            row,
            PopupAnchor::TopRight,
            PopupGravity::BottomRight,
            point(px(super::CARD_INSET + 6.), px(0.)),
        ),
    };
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
            anchor_rect,
            anchor,
            gravity,
            constraint_adjustment: PopupConstraintAdjustment::FLIP_X
                | PopupConstraintAdjustment::FLIP_Y
                | PopupConstraintAdjustment::SLIDE_X
                | PopupConstraintAdjustment::SLIDE_Y,
            offset,
            grab: false,
        }),
        ..Default::default()
    }
}

struct NativeMenuView {
    card: MenuCard,
}

impl Render for NativeMenuView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Reading the owner's state here redraws this window when it changes.
        let Some(card) = (self.card)(window, cx) else {
            return div().into_any_element();
        };
        // Frosted cards are translucent over the app; alone in a transparent
        // window there's nothing behind them, so back them with the opaque bg.
        let backing = gpui::Hsla {
            a: 1.0,
            ..Theme::of(cx).bg
        };
        // The root always fills the window, so it can't say how big the card
        // is; an absolute child sizes to its content, and the window follows.
        div()
            .size_full()
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .rounded(px(super::CARD_RADIUS))
                    .bg(backing)
                    .child(card)
                    .child(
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
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Empty, TestAppContext, VisualTestContext};

    struct Owner {
        menu: NativeMenu,
        at: Option<Point<Pixels>>,
    }

    impl Render for Owner {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let owner = cx.weak_entity();
            let layer = self.menu.sync(
                self.at.map(MenuPlace::At),
                window,
                cx,
                entity_card(owner.clone(), |_: &mut Self, _, _| {
                    Some(div().w(px(120.)).h(px(80.)).into_any_element())
                }),
                entity_dismiss(owner, |this: &mut Self, cx| {
                    this.at = None;
                    cx.notify();
                }),
            );
            div().size_full().children(layer).child(Empty)
        }
    }

    #[gpui::test]
    fn opens_its_own_window_and_closes_it(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::dark()));
        let menu = NativeMenu::default();
        menu.0.borrow_mut().unsupported = false;
        let (owner, cx) = cx.add_window_view(|_, _| Owner {
            menu: menu.clone(),
            at: None,
        });
        // An inactive app window dismisses its menu, as on losing focus.
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        let windows = |cx: &mut VisualTestContext| cx.update(|_, cx| cx.windows().len());
        assert_eq!(windows(cx), 1);

        owner.update(cx, |owner, cx| {
            owner.at = Some(point(px(40.), px(30.)));
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(windows(cx), 2, "the menu opens in a window of its own");
        assert!(menu.is_active());
        let popup = menu.0.borrow().window.expect("the menu's window");
        // The test platform resizes without a resize callback: read its bounds.
        let fitted = cx.update(|_, cx| popup.update(cx, |_, window, _| window.bounds().size));
        assert_eq!(fitted.ok(), Some(size(px(120.), px(80.))), "the window fits the card");

        // A press in the app window dismisses it, and its window goes.
        cx.simulate_mouse_down(point(px(5.), px(5.)), gpui::MouseButton::Left, Default::default());
        cx.run_until_parked();
        assert_eq!(owner.read_with(cx, |owner, _| owner.at), None);
        assert_eq!(windows(cx), 1);
        assert!(!menu.is_active());
    }
}
