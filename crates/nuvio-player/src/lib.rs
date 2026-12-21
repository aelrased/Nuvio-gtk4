//! Embedded libmpv player for the desktop app.
//!
//! - [`mpv`]: runtime binding to libmpv (no build-time SDK), loaded with `libloading`.
//! - [`player`] (Windows): one playback session embedded in a Win32 host window, plus the shared
//!   render-API path used by the GTK4 client on Windows.
//! - [`linux`] (Linux only): X11/Wayland embedding for the Tauri shell and the headless render-API
//!   path used by the GTK4 client.
//! - [`macos`] (macOS only): independent render-API backend (Quartz + CoreAudio + VideoToolbox),
//!   sharing only the portable types/plumbing in [`common`] with Linux.

#[cfg(windows)]
mod enhance;
mod levels;
mod picture;
#[cfg(any(not(windows), feature = "gtk4-render"))]
mod visuals;
pub mod mpv;

#[cfg(feature = "gtk4-render")]
pub mod render_gl;

#[cfg(windows)]
pub mod player;
#[cfg(windows)]
pub mod win;

#[cfg(not(windows))]
mod common;
#[cfg(not(windows))]
pub use common::*;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;

use std::path::PathBuf;
use thiserror::Error;

pub use levels::{Enhancement, Motion};
pub use picture::{AnimeMode, Picture};

#[derive(Debug, Error)]
pub enum PlayerError {
    #[error("libmpv: {0}")]
    Library(String),
    #[error("mpv: {0}")]
    Mpv(String),
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
}

#[cfg(windows)]
pub use player::{
    Chapter, DecoderPriority, LoadRequest, Player, PlayerCommand, PlayerSnapshot, ResizeMode, SnapshotSink,
    SubtitleStyle, Track, VideoConfig,
};

/// Finds the libmpv shared library on Windows: `NUVIO_LIBMPV` (full path) first, then next to the
/// executable.
#[cfg(windows)]
pub fn locate_libmpv() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("NUVIO_LIBMPV").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(path);
    }
    let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    Some(exe_dir.join("libmpv-2.dll")).filter(|p| p.is_file())
}

/// Finds libmpv on Linux. `NUVIO_LIBMPV` overrides everything; otherwise the system soname is
/// used (resolved by the dynamic loader, e.g. `/usr/lib/x86_64-linux-gnu/libmpv.so.2`).
#[cfg(target_os = "linux")]
pub fn locate_libmpv() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("NUVIO_LIBMPV").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(path);
    }
    const CANDIDATES: &[&str] = &[
        "libmpv.so.2",
        "/usr/lib/x86_64-linux-gnu/libmpv.so.2",
        "/usr/lib/libmpv.so.2",
        "/usr/local/lib/libmpv.so.2",
    ];
    CANDIDATES
        .iter()
        .map(PathBuf::from)
        .find(|p| p.is_file() || p.to_str() == Some("libmpv.so.2"))
}

/// Finds libmpv on macOS. `NUVIO_LIBMPV` overrides everything; otherwise the bundled dylib
/// (inside the `.app` bundle: `Contents/Frameworks`, `Contents/Resources`, `Contents/MacOS`),
/// Homebrew's `libmpv.2.dylib`, or the system loader path is used.
#[cfg(target_os = "macos")]
pub fn locate_libmpv() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("NUVIO_LIBMPV").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(path);
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("libmpv.2.dylib"));
            candidates.push(dir.join("lib").join("libmpv.2.dylib"));
            candidates.push(dir.join("..").join("lib").join("libmpv.2.dylib"));
            candidates.push(dir.join("..").join("Frameworks").join("libmpv.2.dylib"));
            candidates.push(dir.join("..").join("Resources").join("libmpv.2.dylib"));
            candidates.push(dir.join("..").join("Resources").join("lib").join("libmpv.2.dylib"));
        }
    }
    for path in [
        "/opt/homebrew/lib/libmpv.2.dylib",
        "/usr/local/lib/libmpv.2.dylib",
        "/opt/homebrew/opt/mpv/lib/libmpv.2.dylib",
        "/usr/local/opt/mpv/lib/libmpv.2.dylib",
    ] {
        candidates.push(PathBuf::from(path));
    }
    candidates
        .into_iter()
        .find(|p| p.is_file())
        .or_else(|| Some(PathBuf::from("libmpv.2.dylib")))
}
