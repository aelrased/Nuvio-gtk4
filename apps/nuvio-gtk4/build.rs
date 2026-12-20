//! Bundles the prebuilt VyseTV Usenet engine the same way VyseTV does: the file is downloaded and
//! verified at BUILD time and shipped beside the app (no Go source, no runtime download).
//!
//! `vyse-usenet` stays a separate process — nothing is linked into the GTK binary. Override with
//! `NUVIO_USENET_ENGINE=/path/to/vyse-usenet`, or skip the download with `NUVIO_USENET_SKIP_DOWNLOAD=1`.
//! Windows x64 uses `vyse-usenet-windows-amd64.zip` (sha256 from VyseTV's `binaries/manifest.json`).

use sha2::{Digest, Sha256};
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

const BASE: &str = "https://gitlab.com/ayman707-ux/vysetv/-/raw/main/packages/vyse_usenet/binaries";
/// (target os, target arch, zip file, SHA-256 from `binaries/manifest.json`).
const ASSETS: &[(&str, &str, &str, &str)] = &[
    (
        "linux",
        "x86_64",
        "vyse-usenet-linux-amd64.zip",
        "517f5c90e121cf9f122a354fce005383eae520e7430d2e5bf1a1dbd89605c9a0",
    ),
    (
        "linux",
        "aarch64",
        "vyse-usenet-linux-arm64.zip",
        "6aa6b6be5cb03cbca9d7694f8e40061cde32f05131d7f8bd8b64d118f842a648",
    ),
    (
        "windows",
        "x86_64",
        "vyse-usenet-windows-amd64.zip",
        "9821a4739a89db5742a2134933593295d483bc35363ef70f27429a86c2897936",
    ),
];

/// Name the engine is shipped under: Windows needs the `.exe` extension.
fn engine_filename(target_os: &str) -> &'static str {
    if target_os == "windows" {
        "vyse-usenet.exe"
    } else {
        "vyse-usenet"
    }
}

#[cfg(unix)]
fn executable(path: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn executable(_path: &std::path::Path) -> bool {
    true
}

fn sha_matches(path: &PathBuf, expected: &str) -> bool {
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    format!("{:x}", Sha256::digest(&bytes)).eq_ignore_ascii_case(expected)
}

/// Unpacks the single engine binary from the zip. Linux keeps using `unzip`; on Windows PowerShell's
/// `Expand-Archive` is used so the build does not depend on a third-party unzip being installed.
fn unpack(zip: &PathBuf, dir: &PathBuf) -> bool {
    #[cfg(windows)]
    {
        let zip = zip.to_string_lossy().replace('\'', "''");
        let dir = dir.to_string_lossy().replace('\'', "''");
        let script = format!("Expand-Archive -LiteralPath '{zip}' -DestinationPath '{dir}' -Force");
        Command::new("powershell")
            .args(["-NoProfile", "-Command", &script])
            .status()
            .is_ok_and(|status| status.success())
    }
    #[cfg(not(windows))]
    {
        Command::new("unzip")
            .args(["-o", "-j"])
            .arg(zip)
            .arg("-d")
            .arg(dir)
            .status()
            .is_ok_and(|status| status.success())
    }
}

fn ship(dest: &PathBuf, out: &PathBuf, filename: &str) {
    // `OUT_DIR` is target/<profile>/build/<pkg>/out; three ancestors up is target/<profile>.
    if let Some(profile_dir) = out.ancestors().nth(3) {
        let lib = profile_dir.join("lib");
        if fs::create_dir_all(&lib).is_ok() {
            let shipped = lib.join(filename);
            if fs::copy(dest, &shipped).is_err() {
                println!("cargo:warning=Could not ship the Usenet engine next to the binary");
                return;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&shipped, fs::Permissions::from_mode(0o755));
            }
            println!("cargo:rustc-env=NUVIO_USENET_BUNDLED={}", shipped.display());
        }
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=NUVIO_USENET_ENGINE");
    println!("cargo:rerun-if-env-changed=NUVIO_USENET_SKIP_DOWNLOAD");
    println!("cargo:rerun-if-changed=build.rs");

    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let lib_dir = manifest.join("lib");
    let filename = engine_filename(&target_os);
    let dest = lib_dir.join(filename);
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    if dest.is_file() && (target_os != "linux" || executable(&dest)) {
        ship(&dest, &out, filename);
        return;
    }
    if env::var_os("NUVIO_USENET_ENGINE").is_some()
        || env::var_os("NUVIO_USENET_SKIP_DOWNLOAD").is_some()
    {
        return;
    }

    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let Some((_, _, file, sha)) = ASSETS
        .iter()
        .find(|(os, target_arch, _, _)| *os == target_os && *target_arch == arch)
    else {
        println!(
            "cargo:warning=No prebuilt Usenet engine for {target_os}/{arch}; set NUVIO_USENET_ENGINE"
        );
        return;
    };

    let zip = out.join(file);
    if !zip.is_file() {
        let url = format!("{BASE}/{file}");
        println!("cargo:warning=Downloading Usenet engine {file}");
        let status = Command::new("curl")
            .args(["-fsSL", "--retry", "3", "-o"])
            .arg(&zip)
            .arg(&url)
            .status();
        if !status.is_ok_and(|status| status.success()) {
            println!("cargo:warning=Could not download the Usenet engine; set NUVIO_USENET_ENGINE");
            return;
        }
    }
    if !sha_matches(&zip, sha) {
        println!(
            "cargo:warning=Usenet engine checksum mismatch; remove {} and rebuild",
            zip.display()
        );
        return;
    }

    if fs::create_dir_all(&lib_dir).is_err() {
        println!("cargo:warning=Could not create {}", lib_dir.display());
        return;
    }
    if !unpack(&zip, &lib_dir) {
        println!("cargo:warning=Could not unpack the Usenet engine");
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dest, fs::Permissions::from_mode(0o755));
    }
    ship(&dest, &out, filename);
}
