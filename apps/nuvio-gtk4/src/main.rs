// Release builds are a GUI app on Windows (no console window). Debug keeps it for the
// selftest/diagnostics on stderr.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod gl_loader;
mod gtk_ui;
mod player_service;

use gtk4::prelude::*;
use std::sync::{Arc, Mutex, OnceLock};

static DEEP_LINKS: OnceLock<Vec<String>> = OnceLock::new();
static DEEP_LINK_HANDLER: OnceLock<Mutex<Option<Arc<dyn Fn(String) + Send + Sync>>>> = OnceLock::new();

/// `nuvio://` URLs passed on the command line (OAuth callbacks and future deep links).
pub fn deep_links() -> &'static [String] {
    DEEP_LINKS.get_or_init(Vec::new)
}

fn handler() -> &'static Mutex<Option<Arc<dyn Fn(String) + Send + Sync>>> {
    DEEP_LINK_HANDLER.get_or_init(|| Mutex::new(None))
}

/// Installed by the GTK shell; receives URLs from startup args and GApplication `open`.
pub fn set_deep_link_handler(callback: impl Fn(String) + Send + Sync + 'static) {
    if let Ok(mut slot) = handler().lock() {
        *slot = Some(Arc::new(callback));
    }
}

/// Delivers one URI to the shell, scheduling the callback on the GTK main loop.
pub fn deliver_deep_link(url: String) {
    let callback = handler().lock().ok().and_then(|slot| slot.clone());
    if let Some(callback) = callback {
        glib::idle_add_local_once(move || callback(url));
    }
}

/// Makes a double-clicked exe find the MSYS2 GTK runtime data without the shell wrapper:
/// gdk-pixbuf loaders (GIF/WebP animation), icon themes and GSettings schemas.
#[cfg(windows)]
fn configure_windows_runtime() {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::{Path, PathBuf};

    unsafe extern "system" {
        fn GetModuleHandleW(name: *const u16) -> *mut std::ffi::c_void;
        fn GetModuleFileNameW(module: *mut std::ffi::c_void, filename: *mut u16, size: u32) -> u32;
    }

    let dll_name: Vec<u16> = "libgdk_pixbuf-2.0-0.dll\0".encode_utf16().collect();
    let prefix: Option<PathBuf> = unsafe {
        let module = GetModuleHandleW(dll_name.as_ptr());
        if module.is_null() {
            None
        } else {
            let mut buffer = vec![0u16; 1024];
            let len = GetModuleFileNameW(module, buffer.as_mut_ptr(), buffer.len() as u32) as usize;
            if len == 0 {
                None
            } else {
                PathBuf::from(OsString::from_wide(&buffer[..len]))
                    .parent()
                    .and_then(Path::parent)
                    .map(Path::to_path_buf)
            }
        }
    };
    let Some(prefix) = prefix else { return };

    let share = prefix.join("share");
    unsafe {
        if std::env::var_os("XDG_DATA_DIRS").is_none() {
            std::env::set_var("XDG_DATA_DIRS", &share);
        }
        if std::env::var_os("GSETTINGS_SCHEMA_DIR").is_none() {
            std::env::set_var("GSETTINGS_SCHEMA_DIR", share.join("glib-2.0").join("schemas"));
        }
    }

    if std::env::var_os("GDK_PIXBUF_MODULE_FILE").is_some() {
        return;
    }
    let base = prefix.join("lib").join("gdk-pixbuf-2.0");
    let Ok(entries) = std::fs::read_dir(&base) else { return };
    for entry in entries.flatten() {
        let dir = entry.path();
        let cache = dir.join("loaders.cache");
        if cache.is_file() {
            unsafe {
                std::env::set_var("GDK_PIXBUF_MODULE_FILE", &cache);
                std::env::set_var("GDK_PIXBUF_MODULEDIR", dir.join("loaders"));
            }
            break;
        }
    }
}

/// Inside a `.app` bundle (`Contents/MacOS/nuvio-gtk4`), point GTK at the bundled data: settings
/// schemas, gdk-pixbuf loaders (WebP/GIF) and icon themes under `Contents/Resources`.
#[cfg(target_os = "macos")]
fn configure_macos_runtime() {
    use std::path::PathBuf;

    let Ok(exe) = std::env::current_exe() else { return };
    let Some(contents) = exe.parent().and_then(|macos| macos.parent()) else { return };
    if contents.file_name().and_then(|name| name.to_str()) != Some("Contents") {
        return;
    }
    let resources = contents.join("Resources");
    if !resources.is_dir() {
        return;
    }
    let share = resources.join("share");
    unsafe {
        if std::env::var_os("XDG_DATA_DIRS").is_none() && share.is_dir() {
            std::env::set_var("XDG_DATA_DIRS", &share);
        }
        if std::env::var_os("GSETTINGS_SCHEMA_DIR").is_none() {
            let schemas = share.join("glib-2.0").join("schemas");
            if schemas.is_dir() {
                std::env::set_var("GSETTINGS_SCHEMA_DIR", schemas);
            }
        }
        if std::env::var_os("GTK_DATA_PREFIX").is_none() {
            std::env::set_var("GTK_DATA_PREFIX", &resources);
        }
    }
    if std::env::var_os("GDK_PIXBUF_MODULE_FILE").is_some() {
        return;
    }
    let candidates = [
        resources.join("lib").join("gdk-pixbuf-2.0").join("2.10.0").join("loaders.cache"),
        resources.join("share").join("gdk-pixbuf-2.0").join("2.10.0").join("loaders.cache"),
    ];
    let Some(cache) = candidates.into_iter().find(|cache| cache.is_file()) else { return };
    let modules = cache.parent().unwrap_or(&resources).join("loaders");
    let modules = if modules.is_dir() { modules } else { resources.join("lib").join("gdk-pixbuf-2.0").join("2.10.0").join("loaders") };
    let mut module_file = cache.clone();
    if let Ok(template) = std::fs::read_to_string(&cache) {
        if template.contains("@RESOURCES@") {
            // build-macos.sh writes a relocatable cache; materialize it under the user cache dir.
            let rewritten = template.replace("@RESOURCES@", &resources.to_string_lossy());
            let dir = std::env::var_os("HOME")
                .map(PathBuf::from)
                .map(|home| home.join("Library").join("Caches").join("NuvioNextGen"))
                .unwrap_or_else(|| resources.clone());
            if std::fs::create_dir_all(&dir).is_ok() {
                let materialized = dir.join("gdk-pixbuf-loaders.cache");
                if std::fs::write(&materialized, rewritten).is_ok() {
                    module_file = materialized;
                }
            }
        }
    }
    unsafe {
        std::env::set_var("GDK_PIXBUF_MODULE_FILE", module_file);
        if modules.is_dir() {
            std::env::set_var("GDK_PIXBUF_MODULEDIR", modules);
        }
    }
}

fn main() -> glib::ExitCode {
    #[cfg(windows)]
    configure_windows_runtime();
    #[cfg(target_os = "macos")]
    configure_macos_runtime();
    let links: Vec<String> = std::env::args()
        .skip(1)
        .filter(|argument| argument.starts_with("nuvio://"))
        .collect();
    let _ = DEEP_LINKS.set(links);
    // Video buffers are tens of MB; make glibc serve them from mmap so they go back to the OS
    // when a playback session closes (RSS stays flat across open/close cycles).
    #[cfg(target_os = "linux")]
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024);
    }
    let application = gtk4::Application::builder()
        .application_id("com.nuvio.astra.gtk")
        .build();
    application.connect_startup(|_| gtk_ui::load_css());
    application.connect_open(|_app, files, _n| {
        for file in files {
            let uri = file.uri();
            if uri.starts_with("nuvio://") {
                deliver_deep_link(uri.to_string());
            }
        }
    });
    application.connect_activate(app::activate);
    application.run()
}
