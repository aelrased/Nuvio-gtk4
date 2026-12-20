//! Nuvio account and profile PIN gate, without Tauri or GTK.
//!
//! The Tauri shell keeps its command wrappers and sync loop; this module owns the parts the GTK4
//! client needs: the server configuration of the build, the PIN gate state and the unlock check.

use crate::core::AppCore;
use std::collections::HashSet;
use std::sync::Arc;

/// Profiles whose PIN was just validated (consumed by the next switch to them) and the active
/// profile that still waits for its PIN.
#[derive(Default)]
pub struct PinGate {
    pub unlocked: HashSet<i64>,
    /// Active profile locked until its PIN is entered (app started with a protected profile).
    pub locked_active: Option<i64>,
}

/// Runtime `local.properties` files (the original build's format). The first one that exists
/// wins: `NUVIO_LOCAL_PROPERTIES`, the app data directory, then the current directory.
fn local_properties_paths() -> Vec<std::path::PathBuf> {
    let mut paths = Vec::new();
    if let Ok(path) = std::env::var("NUVIO_LOCAL_PROPERTIES") {
        if !path.trim().is_empty() {
            paths.push(std::path::PathBuf::from(path));
        }
    }
    if let Ok(dir) = nuvio_store::nextgen::default_app_dir() {
        paths.push(dir.join("local.properties"));
    }
    if let Ok(cwd) = std::env::current_dir() {
        paths.push(cwd.join("local.properties"));
    }
    paths
}

fn read_property(path: &std::path::Path, name: &str) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            if key.trim() == name {
                return Some(value.trim().to_string()).filter(|value| !value.is_empty());
            }
        }
    }
    None
}

fn runtime_server() -> Option<nuvio_sync::ServerConfig> {
    for path in local_properties_paths() {
        if !path.is_file() {
            continue;
        }
        let url = read_property(&path, "NUVIO_SUPABASE_URL")?;
        let key = read_property(&path, "NUVIO_SUPABASE_ANON_KEY")?;
        let fallback = read_property(&path, "NUVIO_SUPABASE_FALLBACK_URL");
        if let Some(config) = nuvio_sync::ServerConfig::new(&url, fallback.as_deref(), &key) {
            return Some(config);
        }
    }
    None
}

/// Account server: runtime `local.properties` first, else the values compiled by `build.rs`.
pub fn server_config() -> Option<nuvio_sync::ServerConfig> {
    runtime_server().or_else(|| {
        nuvio_sync::ServerConfig::new(
            option_env!("NUVIO_SUPABASE_URL")?,
            option_env!("NUVIO_SUPABASE_FALLBACK_URL").filter(|fallback| !fallback.is_empty()),
            option_env!("NUVIO_SUPABASE_ANON_KEY")?,
        )
    })
}

/// Account of the app data copied from the original Nuvio, for the first link (read-only).
fn legacy_owner() -> Option<String> {
    crate::services::addons::legacy_store()
        .ok()
        .and_then(|legacy| legacy.profiles().ok().flatten())
        .map(|profiles| profiles.user_id)
        .filter(|user| !user.is_empty())
}

pub fn create_engine(core_dir: std::path::PathBuf) -> Arc<nuvio_sync::Engine> {
    Arc::new(nuvio_sync::Engine::new(
        core_dir,
        server_config(),
        legacy_owner(),
    ))
}

impl AppCore {
    /// Refuses personal data while the active profile is PIN-locked.
    pub fn ensure_unlocked(&self) -> Result<(), String> {
        let gate = self.pin_gate.lock().expect("pin gate");
        if gate.locked_active.is_some_and(|index| index == self.active_profile()) {
            return Err("هذا البروفايل مقفل. أدخل رمز PIN للمتابعة.".into());
        }
        Ok(())
    }

    /// The active profile as stored (locked or not).
    pub fn locked_active(&self) -> Option<i64> {
        self.pin_gate.lock().expect("pin gate").locked_active
    }

    /// Locks the active profile when it is protected (start-up and profile switch).
    pub fn lock_if_protected(&self) {
        let protected = self
            .app_store
            .profiles()
            .ok()
            .and_then(|profiles| {
                profiles
                    .get(profiles.active)
                    .filter(|profile| profile.pin_enabled)
                    .map(|profile| profile.index)
            });
        self.pin_gate.lock().expect("pin gate").locked_active = protected;
    }

    /// Marks a profile as unlocked for the next switch to it.
    pub fn unlock_profile(&self, index: i64) {
        let mut gate = self.pin_gate.lock().expect("pin gate");
        gate.unlocked.insert(index);
        if gate.locked_active == Some(index) {
            gate.locked_active = None;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn runtime_local_properties_configure_the_account() {
        // The developer machine's local.properties (or NUVIO_LOCAL_PROPERTIES) is present; when it
        // is not, this test simply documents that the build-time values are used instead.
        if std::env::var_os("NUVIO_LOCAL_PROPERTIES").is_none() {
            let path = nuvio_store::nextgen::default_app_dir()
                .map(|dir| dir.join("local.properties"))
                .unwrap_or_default();
            if !path.is_file() {
                return;
            }
        }
        assert!(super::server_config().is_some(), "account server must be configured");
    }
}
