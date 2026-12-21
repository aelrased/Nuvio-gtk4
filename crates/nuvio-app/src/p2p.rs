//! Torrent sources through the shipped Nuvio Engine (libtorrent), shared by every shell.
//!
//! The engine serves a local HTTP URL for the selected file; the player opens it like any direct
//! stream. Consent is per profile (`settings.p2p.enabled`); without it the caller gets
//! [`NEEDS_CONSENT`] and can show the notice.

use crate::AppCore;
use nuvio_core::stream::StreamItem;
use nuvio_p2p::{EngineConfig, PreparedStream, StreamRequest};
use nuvio_store::settings::P2pSettings;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

/// Error code the UI answers with the P2P notice (consent), then retries.
pub const NEEDS_CONSENT: &str = "P2P_CONSENT_REQUIRED";

pub fn engine_dll() -> Result<PathBuf, String> {
    nuvio_p2p::locate_engine().ok_or_else(|| {
        "محرك P2P (libnuvio_engine.so) غير مثبت مع هذه النسخة.".to_string()
    })
}

/// Engine folders: state with the app data, the (large) piece cache under the user cache dir.
pub fn engine_config(core: &AppCore, settings: &P2pSettings) -> EngineConfig {
    #[cfg(target_os = "macos")]
    let cache_base = std::env::var_os("HOME")
        .map(|home| Path::new(&home).join("Library").join("Caches"))
        .unwrap_or_else(std::env::temp_dir);
    #[cfg(not(target_os = "macos"))]
    let cache_base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| Path::new(&home).join(".cache")))
        .unwrap_or_else(std::env::temp_dir);
    EngineConfig {
        data_dir: core.app_store.dir().join("p2p"),
        cache_dir: cache_base.join("NuvioNextGen").join("p2p-cache"),
        disk_cache_bytes: settings.cache_bytes(),
        upload: settings.enable_upload,
        profile: settings.profile_value(),
    }
}

/// What the original passes to the engine for an addon stream: info hash (or the magnet's),
/// `fileIdx`, `behaviorHints.filename`, and the stream's trackers (`tracker:` sources, magnet `tr`).
pub fn request_for(stream: &StreamItem) -> Result<StreamRequest, String> {
    let magnet = [stream.url.as_deref(), stream.external_url.as_deref()]
        .into_iter()
        .flatten()
        .find(|url| url.trim_start().to_ascii_lowercase().starts_with("magnet:"));
    let info_hash = stream
        .info_hash
        .clone()
        .filter(|hash| !hash.trim().is_empty())
        .or_else(|| magnet.and_then(nuvio_p2p::info_hash_from_magnet))
        .ok_or("مصدر التورنت لا يحمل hash.")?;
    let mut trackers: Vec<String> = stream
        .sources
        .iter()
        .filter_map(|source| {
            let source = source.trim();
            match source.strip_prefix("tracker:") {
                Some(tracker) => Some(tracker.trim().to_string()),
                None if source.contains("://") => Some(source.to_string()),
                None => None,
            }
        })
        .collect();
    if let Some(magnet) = magnet {
        trackers.extend(nuvio_p2p::trackers_from_magnet(magnet));
    }
    Ok(StreamRequest {
        info_hash: nuvio_p2p::canonical_info_hash(&info_hash)?,
        file_index: stream.file_idx.and_then(|index| i32::try_from(index).ok()),
        filename: stream.behavior_hints.filename.clone(),
        trackers,
    })
}

/// The magnet URI identifying a torrent stream (info hash + trackers), for downloads that
/// outlive the ephemeral local stream URL.
pub fn magnet_for(stream: &StreamItem) -> Result<String, String> {
    let request = request_for(stream)?;
    nuvio_p2p::magnet_uri(&request.info_hash, &request.trackers)
}

/// Starts the P2P session of a torrent stream from the last search.
pub async fn prepare(core: &AppCore, key: &str) -> Result<PreparedStream, String> {
    let stream = core
        .streams
        .get(key)
        .ok_or_else(|| "مصدر غير معروف (أعد البحث).".to_string())?;
    let settings = core
        .app_store
        .profile_settings(core.active_profile())
        .map_err(|error| error.to_string())?
        .p2p;
    if !settings.enabled {
        return Err(NEEDS_CONSENT.into());
    }
    let request = request_for(&stream)?;
    let config = engine_config(core, &settings);
    let dll = engine_dll()?;
    *core.p2p_prepared.lock().expect("p2p prepared") = None;
    let service = core.p2p.clone();
    let prepared = tokio::task::spawn_blocking(move || service.start(&dll, &config, &request))
        .await
        .map_err(|error| error.to_string())??;
    *core.p2p_prepared.lock().expect("p2p prepared") =
        Some((key.to_string(), prepared.clone()));
    Ok(prepared)
}

/// The local URL prepared for `key` (used to resume).
pub fn prepared_url(core: &AppCore, key: &str) -> Option<String> {
    let prepared = core.p2p_prepared.lock().expect("p2p prepared");
    prepared
        .as_ref()
        .filter(|(prepared_key, _)| prepared_key == key && core.p2p.is_active())
        .map(|(_, stream)| stream.url.clone())
}

/// Ends the P2P session that belongs to a player session (off the calling thread).
pub fn on_player_closed(core: &AppCore, session: u64) {
    if session != 0
        && core
            .p2p_session
            .compare_exchange(session, 0, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    {
        *core.p2p_prepared.lock().expect("p2p prepared") = None;
        let service = core.p2p.clone();
        std::thread::spawn(move || service.stop());
    }
}
