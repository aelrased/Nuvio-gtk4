//! Forward the optional credentials/endpoints from `local.properties` to `option_env!`
//! in the shared services (the Tauri shell has its own build script for the same keys).

fn main() {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let candidates = [
        manifest.join("../../local.properties"),
        manifest.join("../../../local.properties"),
    ];
    for props in &candidates {
        println!("cargo:rerun-if-changed={}", props.display());
    }
    for key in [
        "NUVIO_SUPABASE_URL",
        "NUVIO_SUPABASE_ANON_KEY",
        "NUVIO_SUPABASE_FALLBACK_URL",
        "TRAKT_CLIENT_ID",
        "TRAKT_CLIENT_SECRET",
        "SIMKL_CLIENT_ID",
        "MDBLIST_CLIENT_ID",
        "NUVIO_TRAKT_API_URL",
        "NUVIO_SIMKL_API_URL",
        "NUVIO_MDBLIST_API_URL",
        "NUVIO_INTRODB_API_URL",
        "NUVIO_ANISKIP_API_URL",
        "NUVIO_ANIME_MAPPING_API_URL",
        "NUVIO_ANIMESKIP_API_URL",
    ] {
        println!("cargo:rerun-if-env-changed={key}");
    }

    let file = candidates
        .iter()
        .find_map(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_default();
    let value = |key: &str| -> String {
        std::env::var(key)
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| {
                file.lines()
                    .map(|line| line.trim_start_matches('\u{feff}').trim())
                    .filter(|line| !line.starts_with('#'))
                    .find_map(|line| {
                        line.split_once('=')
                            .filter(|(name, _)| name.trim() == key)
                            .map(|(_, value)| value.trim().to_string())
                    })
                    .unwrap_or_default()
            })
    };

    for (key, env_name) in [
        ("TRAKT_CLIENT_ID", "NUVIO_TRAKT_CLIENT_ID"),
        ("TRAKT_CLIENT_SECRET", "NUVIO_TRAKT_CLIENT_SECRET"),
        ("SIMKL_CLIENT_ID", "NUVIO_SIMKL_CLIENT_ID"),
        ("MDBLIST_CLIENT_ID", "NUVIO_MDBLIST_CLIENT_ID"),
    ] {
        let value = value(key);
        if !value.is_empty() {
            println!("cargo:rustc-env={env_name}={value}");
        }
    }
    for key in [
        "NUVIO_SUPABASE_URL",
        "NUVIO_SUPABASE_FALLBACK_URL",
        "NUVIO_SUPABASE_ANON_KEY",
    ] {
        let value = value(key);
        if !value.is_empty() {
            println!("cargo:rustc-env={key}={value}");
        }
    }
    for key in [
        "NUVIO_TRAKT_API_URL",
        "NUVIO_SIMKL_API_URL",
        "NUVIO_MDBLIST_API_URL",
        "NUVIO_INTRODB_API_URL",
        "NUVIO_ANISKIP_API_URL",
        "NUVIO_ANIME_MAPPING_API_URL",
        "NUVIO_ANIMESKIP_API_URL",
    ] {
        let value = value(key);
        if !value.is_empty() {
            println!("cargo:rustc-env={key}={value}");
        }
    }
}
