//! Shared, UI-agnostic application core.
//!
//! Everything here must compile without Tauri and without GTK. It is used by:
//! - the existing Tauri shell (`apps/nuvio-desktop`), through re-exports;
//! - the native GTK4 client (`apps/nuvio-gtk4`).
//!
//! Moving a module here is deliberate: keep the Tauri commands as thin wrappers in the desktop app.

pub mod account;
pub mod api;
pub mod audio_sync;
pub mod core;
pub mod p2p;
pub mod playback;
pub mod services;
pub mod streams;
pub mod whisper;

pub use core::AppCore;

use std::future::Future;
use std::sync::OnceLock;

/// Spawns a background future even when the caller has no Tokio runtime context.
///
/// Replaces the Tauri-specific `tauri::async_runtime::spawn` used before the core was extracted.
pub fn spawn<F>(future: F) -> tokio::task::JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        return handle.spawn(future);
    }
    static FALLBACK: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    FALLBACK
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("nuvio-app fallback runtime")
        })
        .spawn(future)
}
