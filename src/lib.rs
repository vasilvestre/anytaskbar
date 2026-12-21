//! Taskbar widget for the Windows taskbar and the Linux COSMIC panel: a small transparent Rune
//! overlay that sits in the taskbar band. It shows a few short readouts, reacts to clicks when
//! interactive, tracks whether the taskbar is on screen, adapts its text contrast to a light or
//! dark taskbar, and keeps itself above Explorer.
//!
//! On Linux the widget uses Wayland layer-shell through Rune. COSMIC panels reserve an exclusive
//! zone, so the backend measures the compositor usable area once and reads the COSMIC panel
//! configuration to place the widget in the panel band.

pub use rune;

mod host;
#[cfg(target_os = "linux")]
mod linux;
mod model;
mod place;
mod win;

pub use host::{TaskbarOptions, TaskbarWidget};
#[cfg(target_os = "linux")]
pub use linux::{cosmic_applet_height, cosmic_applet_window_options};
pub use model::{Entry, OnPress, Severity, WIDGET_HEIGHT, WidgetState, view};
pub use place::{DisplayGeometry, widget_origin};
pub use win::debug_probe;
