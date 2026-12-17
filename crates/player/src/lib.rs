//! The player, as a library: playback, settings, and the state the interface is shown.
//!
//! Two programs are built on it. `bitspring-video` (this crate's binary) opens its own window;
//! on the Mac that window carries the SwiftUI interface. On Windows the WinUI application is
//! the program and loads this library through `crates/winhost`.

// Playback exists where there is a renderer for the system: the Mac, Windows and Android.
// The window of this crate's own program (`app`, `surface`) is for the first two; on Android
// the application is the program and loads this library through `crates/androidhost`.
#[cfg(any(target_os = "macos", windows))]
pub mod app;
pub mod chapters;
pub mod ease;
pub mod glance;
pub mod history;
pub mod keys;
pub mod language;
pub mod launch;
#[cfg(any(target_os = "macos", windows, target_os = "android"))]
pub mod levels;
pub mod motion;
pub mod pace;
#[cfg(any(target_os = "macos", windows, target_os = "android"))]
pub mod playback;
pub mod prefs;
pub mod queue;
pub mod refresh;
pub mod report;
pub mod share;
pub mod sharing;
pub mod sidecars;
#[cfg(any(target_os = "macos", windows, target_os = "android"))]
pub mod skips;
pub mod sleep;
pub mod standing;
pub mod steps;
pub mod strain;
pub mod stream;
#[cfg(any(target_os = "macos", windows))]
pub mod surface;
pub use bsv_audio::{Device as SoundDevice, devices as sound_devices};
#[cfg(any(target_os = "macos", windows, target_os = "android"))]
pub mod ui;
