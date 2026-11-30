//! The terminal emulator core shared by the desktop panel and the mobile
//! apps: [`emulator`] (Alacritty) and [`ghostty`] (Ghostty VT on desktop)
//! fold PTY bytes into a grid; [`predict`] paints typing ahead of a remote
//! host's echo once the host has proven it echoes; [`sprite`] draws box,
//! block, Powerline, Braille and legacy glyphs on the cell's pixel grid, so
//! every platform's terminal paints them the same.

pub mod emulator;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
#[path = "emulator_ghostty.rs"]
pub mod ghostty;
pub mod predict;
pub mod sprite;
