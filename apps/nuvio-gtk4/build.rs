//! Bundles the prebuilt Nuvio Usenet engine (`NuvioMedia/nuvio-usenet-engine`): the file is
//! downloaded and verified at BUILD time and shipped beside the app (no Go source, no runtime
//! download). The release is the same one NuvioDesktop pins in its Gradle build.
//!
//! `nuvio-usenet` stays a separate process — nothing is linked into the GTK binary. Override with
//! `NUVIO_USENET_ENGINE=/path/to/nuvio-usenet`, or skip the download with `NUVIO_USENET_SKIP_DOWNLOAD=1`.

use sha2::{Digest, Sha256};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const BASE: &str = "https://github.com/NuvioMedia/nuvio-usenet-engine/releases/download/usenet-desktop-7aa1cabcf859a259";
/// (target os, target arch, release asset, SHA-256 from NuvioDesktop's `composeApp/build.gradle.kts`).
const ASSETS: &[(&str, &str, &str, &str)] = &[
    (
        "linux",
        "x86_64",
        "nuvio-usenet-linux-x64",
        "e9afe46ed82743dda1976c0971f44d220573febda83e2fbd7dcf23740914e6c4",
    ),
    (
        "windows",
        "x86_64",
        "nuvio-usenet-windows-x64.exe",
        "5e475c328efb57213430f89d19da590d105f40e0a8ad0f45dd4abb2c2c19a1f6",
    ),
    (
        "macos",
        "aarch64",
        "nuvio-usenet-macos-arm64",
        "78634a5a019e4063f96be39cb789e1208cb11a40800460aa0cb7d01ab9f4dd90",
    ),
    (
        "macos",
        "x86_64",
        "nuvio-usenet-macos-x64",
        "4a59200b0e5eccbba2ba269e12ac9270a892147b0f2a46ef5337da96cfe17d15",
    ),
];

/// Name the engine is shipped under: Windows needs the `.exe` extension.
fn engine_filename(target_os: &str) -> &'static str {
    if target_os == "windows" {
        "nuvio-usenet.exe"
    } else {
        "nuvio-usenet"
    }
}

#[cfg(unix)]
fn mark_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o755));
}

#[cfg(not(unix))]
fn mark_executable(_path: &Path) {}

#[cfg(unix)]
fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn executable(_path: &Path) -> bool {
    true
}

fn sha_matches(path: &Path, expected: &str) -> bool {
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    format!("{:x}", Sha256::digest(&bytes)).eq_ignore_ascii_case(expected)
}

fn ship(dest: &Path, out: &Path, filename: &str) {
    // `OUT_DIR` is target/<profile>/build/<pkg>/out; three ancestors up is target/<profile>.
    if let Some(profile_dir) = out.ancestors().nth(3) {
        let lib = profile_dir.join("lib");
        if fs::create_dir_all(&lib).is_ok() {
            let shipped = lib.join(filename);
            if fs::copy(dest, &shipped).is_err() {
                println!("cargo:warning=Could not ship the Usenet engine next to the binary");
                return;
            }
            mark_executable(&shipped);
            println!("cargo:rustc-env=NUVIO_USENET_BUNDLED={}", shipped.display());
        }
    }
}

/// Windows only: embeds `assets/nuvio-astra.ico` into the executable as resource ID 1, the
/// application icon Windows shows in Explorer and the taskbar (otherwise GTK4 windows fall back
/// to the stock GTK cube icon).
fn embed_windows_icon(manifest: &Path, out: &Path) {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let icon = manifest.join("assets").join("nuvio-astra.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    if !icon.is_file() {
        println!("cargo:warning=Windows icon not found: {}", icon.display());
        return;
    }
    let rc = out.join("nuvio-icon.rc");
    let res = out.join("nuvio-icon.res");
    let icon_path = icon.to_string_lossy().replace('\\', "/");
    if fs::write(&rc, format!("1 ICON \"{icon_path}\"\n")).is_err() {
        println!("cargo:warning=Could not write the Windows icon resource script");
        return;
    }
    let windres = env::var("WINDRES").ok().filter(|value| !value.is_empty()).unwrap_or_else(|| "windres".into());
    match Command::new(&windres).arg("-i").arg(&rc).arg("-O").arg("coff").arg("-o").arg(&res).status() {
        Ok(status) if status.success() => println!("cargo:rustc-link-arg-bins={}", res.display()),
        Ok(status) => println!("cargo:warning={windres} failed to compile the Windows icon resource ({status}); the exe will show the default GTK icon"),
        Err(error) => println!("cargo:warning={windres} not available for the Windows icon resource ({error}); the exe will show the default GTK icon"),
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=NUVIO_USENET_ENGINE");
    println!("cargo:rerun-if-env-changed=NUVIO_USENET_SKIP_DOWNLOAD");
    println!("cargo:rerun-if-env-changed=WINDRES");
    println!("cargo:rerun-if-changed=build.rs");

    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    embed_windows_icon(&manifest, &PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR")));
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let lib_dir = manifest.join("lib");
    let filename = engine_filename(&target_os);
    let dest = lib_dir.join(filename);
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    if dest.is_file() && (target_os == "windows" || executable(&dest)) {
        ship(&dest, &out, filename);
        return;
    }
    if env::var_os("NUVIO_USENET_ENGINE").is_some()
        || env::var_os("NUVIO_USENET_SKIP_DOWNLOAD").is_some()
    {
        return;
    }

    let Some((_, _, asset, sha)) = ASSETS
        .iter()
        .find(|(os, target_arch, _, _)| *os == target_os && *target_arch == arch)
    else {
        println!(
            "cargo:warning=No prebuilt Usenet engine for {target_os}/{arch}; set NUVIO_USENET_ENGINE"
        );
        return;
    };

    let download = out.join(asset);
    if !download.is_file() || !sha_matches(&download, sha) {
        let url = format!("{BASE}/{asset}");
        println!("cargo:warning=Downloading Usenet engine {asset}");
        let status = Command::new("curl")
            .args(["-fsSL", "--retry", "3", "-o"])
            .arg(&download)
            .arg(&url)
            .status();
        if !status.is_ok_and(|status| status.success()) {
            let _ = fs::remove_file(&download);
            println!("cargo:warning=Could not download the Usenet engine; set NUVIO_USENET_ENGINE");
            return;
        }
    }
    if !sha_matches(&download, sha) {
        let _ = fs::remove_file(&download);
        println!(
            "cargo:warning=Usenet engine checksum mismatch; remove the cached download and rebuild"
        );
        return;
    }

    if fs::create_dir_all(&lib_dir).is_err() {
        println!("cargo:warning=Could not create {}", lib_dir.display());
        return;
    }
    if let Err(error) = fs::copy(&download, &dest) {
        println!("cargo:warning=Could not install the Usenet engine: {error}");
        return;
    }
    mark_executable(&dest);
    ship(&dest, &out, filename);
}
