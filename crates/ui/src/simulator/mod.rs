//! An iOS simulator in the right pane: this Mac's own, live, with touches,
//! typing and its buttons. The device outlives the tab; closing the tab only
//! stops watching it.

#[cfg(target_os = "macos")]
mod body;
#[cfg(target_os = "macos")]
mod device;
#[cfg(target_os = "macos")]
mod model;
#[cfg(target_os = "macos")]
mod motion;
#[cfg(target_os = "macos")]
mod scene;
#[cfg(target_os = "macos")]
mod view;

#[cfg(target_os = "macos")]
pub use view::{SimulatorSurface, agent, available};
#[cfg(target_os = "macos")]
pub use device::Device;

/// The tab's name changed.
pub struct TitleChanged;

/// Xcode's simulators are on macOS only: elsewhere no tab is ever offered.
#[cfg(not(target_os = "macos"))]
mod absent {
    use gpui::{Context, FocusHandle, Focusable, IntoElement, Render, SharedString, Window};

    pub fn available() -> bool {
        false
    }

    pub struct SimulatorSurface(FocusHandle);

    impl SimulatorSurface {
        pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
            Self(cx.focus_handle())
        }

        pub fn title(&self) -> SharedString {
            "Simulator".into()
        }
    }

    impl gpui::EventEmitter<super::TitleChanged> for SimulatorSurface {}

    impl Focusable for SimulatorSurface {
        fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
            self.0.clone()
        }
    }

    impl Render for SimulatorSurface {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            gpui::Empty
        }
    }
}
#[cfg(not(target_os = "macos"))]
pub use absent::{SimulatorSurface, available};
