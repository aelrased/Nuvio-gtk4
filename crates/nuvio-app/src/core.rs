//! UI-agnostic application core shared by the Tauri and GTK4 shells.
//!
//! It owns the stores and service managers, but no window, no Tauri type and no GTK type.
//! The shells decide how to display results and how to run the event loop.

use crate::services;
use crate::streams::StreamCache;
use nuvio_core::client::AddonClient;
use nuvio_player::VideoConfig;
use nuvio_player::mpv::MpvApi;
use nuvio_store::nextgen::AppStore;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub struct AppCore {
    pub client: AddonClient,
    pub app_store: AppStore,
    pub addons: services::addons::AddonContext,
    pub plugins: services::plugins::Manager,
    pub streams: StreamCache,
    pub downloads: services::downloads::Manager,
    pub progress: services::progress::ProgressTracker,
    pub p2p: Arc<nuvio_p2p::P2pService>,
    pub youtube: nuvio_core::youtube::Extractor,
    pub epg: services::epg::EpgStore,
    pub next_up: services::next_up::Lists,
    pub relay: Mutex<Option<nuvio_core::relay::Relay>>,
    pub api: Mutex<Option<Arc<MpvApi>>>,
    pub session: AtomicU64,
    pub video: Mutex<VideoConfig>,
    /// Shared Tokio runtime for shells that call blocking service functions from worker threads.
    pub runtime: tokio::runtime::Runtime,
    /// Nuvio account (session in Rust only) and its sync engine.
    pub account: Arc<nuvio_sync::Engine>,
    /// Profile PIN gate (locked active profile, just-unlocked profiles).
    pub pin_gate: Mutex<crate::account::PinGate>,
    /// Watch Party session (create/join rooms, synced playback, chat).
    pub party: services::party::PartyService,
    /// Torrent stream prepared for the player (search key + local URL).
    pub p2p_prepared: Mutex<Option<(String, nuvio_p2p::PreparedStream)>>,
    /// Player session that owns the P2P session.
    pub p2p_session: AtomicU64,
}

impl AppCore {
    pub fn new() -> Arc<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("nuvio-app Tokio runtime");

        let dir = nuvio_store::nextgen::default_app_dir().expect("app data directory");
        let app_store = AppStore::open(dir.clone()).expect("AppStore");
        // The DNS choice is app-wide: apply it before any HTTP client is built.
        nuvio_core::net::set_dns_config(services::network::settings(&app_store));
        let client = AddonClient::new().expect("HTTP client");
        if let Ok(legacy) = services::addons::legacy_store() {
            let _ = nuvio_store::nextgen::migrate_from_legacy(&app_store, &legacy);
        }

        let addons = services::addons::AddonContext::new(client.clone(), dir.clone());
        let plugins = services::plugins::Manager::new(dir.clone(), client.clone());
        let progress = services::progress::ProgressTracker::new(dir.clone());
        let account = crate::account::create_engine(dir);
        let party = services::party::PartyService::new(account.clone(), app_store.clone(), runtime.handle().clone());
        let locked_active = app_store.profiles().ok().and_then(|profiles| {
            profiles
                .get(profiles.active)
                .filter(|profile| profile.pin_enabled)
                .map(|profile| profile.index)
        });

        Arc::new(Self {
            client,
            app_store,
            addons,
            plugins,
            streams: StreamCache::default(),
            downloads: services::downloads::Manager::new(),
            progress,
            p2p: Arc::new(nuvio_p2p::P2pService::default()),
            youtube: nuvio_core::youtube::Extractor::new().expect("YouTube extractor"),
            epg: Default::default(),
            next_up: Default::default(),
            relay: Mutex::new(None),
            api: Mutex::new(None),
            session: AtomicU64::new(0),
            video: Mutex::new(VideoConfig::default()),
            runtime,
            account,
            pin_gate: Mutex::new(crate::account::PinGate {
                locked_active,
                ..Default::default()
            }),
            party,
            p2p_prepared: Mutex::new(None),
            p2p_session: AtomicU64::new(0),
        })
    }

    pub fn active_profile(&self) -> i64 {
        self.app_store
            .profiles()
            .map(|profiles| profiles.active)
            .unwrap_or(1)
    }

    /// Loads libmpv once and returns `(api, library path)`.
    pub fn ensure_mpv_api(&self) -> Result<(Arc<MpvApi>, std::path::PathBuf), String> {
        let path = nuvio_player::locate_libmpv()
            .ok_or_else(|| "libmpv not found (install libmpv or set NUVIO_LIBMPV)".to_string())?;
        let mut slot = self
            .api
            .lock()
            .map_err(|_| "mpv api lock poisoned".to_string())?;
        if let Some(api) = slot.as_ref() {
            return Ok((api.clone(), path));
        }
        let api = MpvApi::load(&path).map_err(|error| error.to_string())?;
        *slot = Some(api.clone());
        Ok((api, path))
    }

    pub fn next_session(&self) -> u64 {
        self.session.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn set_video_config(&self, config: VideoConfig) {
        if let Ok(mut video) = self.video.lock() {
            *video = config;
        }
    }

    pub fn video_config(&self) -> VideoConfig {
        self.video
            .lock()
            .map(|video| video.clone())
            .unwrap_or_default()
    }

    pub fn clear_relay(&self) {
        if let Ok(mut relay) = self.relay.lock() {
            *relay = None;
        }
    }

    /// The addon manifests of the active profile, as the services expect them.
    /// Call from a worker thread: this blocks on the shared runtime while manifests load.
    pub fn manifests(&self) -> Vec<nuvio_core::manifest::AddonManifest> {
        self.runtime.block_on(async {
            self.addons
                .loaded()
                .await
                .ok()
                .map(|loaded| loaded.manifests.clone())
                .unwrap_or_default()
        })
    }
}

const _: fn() = || {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<AppCore>();
};
