//! Dedicated player-controls window (phase 2 of the Linux parity work).
//!
//! On Windows DWM composites a transparent WebView over the video. On Linux a sibling X11 window
//! cannot alpha-blend over mpv, so Nuvio redirects its controls window offscreen and lets mpv
//! compose it with `overlay-add`. That needs the controls UI in its own window that stays mapped
//! (so WebKit keeps painting).
//!
//! This module owns that window and the session bridge: the main window's `PlayerProvider` pushes
//! the current `PlayerSession` here (`player_overlay_sync`), the page renders the controls, and the
//! snapshot arrives from the existing `player-state` events. Compositing (`XComposite` +
//! `overlay-add`) is wired in the next step; until then this is opt-in (`NUVIO_PLAYER_OVERLAY=1`)
//! and the probe stays available (`NUVIO_PLAYER_OVERLAY_PROBE=1`).

use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

pub const LABEL: &str = "player-overlay";

static SESSION: Mutex<Option<serde_json::Value>> = Mutex::new(None);

pub fn mode_requested() -> bool {
    std::env::var("NUVIO_PLAYER_OVERLAY").ok().as_deref() == Some("1")
}

pub fn probe_requested() -> bool {
    std::env::var("NUVIO_PLAYER_OVERLAY_PROBE").ok().as_deref() == Some("1")
}

fn emit_session(app: &AppHandle, session: &Option<serde_json::Value>) {
    if let Some(window) = app.get_webview_window(LABEL) {
        let _ = window.emit("player-overlay-session", session);
    }
}

/// Creates (or recreates) the controls window over the main window's client area. Main thread.
pub fn open(app: &AppHandle) -> Result<(), String> {
    // Recreate the window only; the mirrored session must survive (it is set before opening).
    destroy_window(app);

    let main = app.get_webview_window("main").ok_or("main window missing")?;
    let size = main.inner_size().map_err(|e| e.to_string())?;
    let pos = main.inner_position().map_err(|e| e.to_string())?;
    let scale = main.scale_factor().unwrap_or(1.0);

    let window = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html".into()))
        .initialization_script("window.__NUVIO_PLAYER_OVERLAY__ = true;")
        .title("")
        .decorations(false)
        .shadow(false)
        .resizable(false)
        .skip_taskbar(true)
        .transparent(true)
        .always_on_top(true)
        .visible(false)
        .inner_size(size.width as f64 / scale, size.height as f64 / scale)
        .position(pos.x as f64 / scale, pos.y as f64 / scale)
        .build()
        .map_err(|e| format!("player overlay window: {e}"))?;
    let _ = window.set_background_color(Some(tauri::window::Color(0, 0, 0, 0)));
    // WebKit paints its own background unless told otherwise; the page must be transparent so mpv
    // can show the video through the areas the controls leave free.
    #[cfg(target_os = "linux")]
    {
        let _ = window.with_webview(|w| {
            use webkit2gtk::WebViewExt;
            w.inner().set_background_color(&gtk::gdk::RGBA::new(0.0, 0.0, 0.0, 0.0));
        });
    }
    window.show().map_err(|e| e.to_string())?;
    window.set_focus().ok();
    // X11: tell the player about this controls window so it can cut the video hole in its bounding
    // shape (mpv stays visible through it). The GTK window is not realized immediately after
    // `show()`, so retry briefly on the main thread until the XID is available.
    #[cfg(target_os = "linux")]
    {
        use std::sync::mpsc;
        let handle = app.clone();
        std::thread::spawn(move || {
            for _ in 0..40 {
                std::thread::sleep(std::time::Duration::from_millis(150));
                let (tx, rx) = mpsc::channel();
                let h = handle.clone();
                // Explicit choice, no automatic switching:
                //   NUVIO_OVERLAY_MODE=alpha -> XComposite + overlay-add (smooth, needs alpha)
                //   anything else / unset    -> XShape cut (controls window with a video hole)
                let mode = std::env::var("NUVIO_OVERLAY_MODE").unwrap_or_default();
                let _ = handle.run_on_main_thread(move || {
                    let Some(window) = h.get_webview_window(LABEL) else { let _ = tx.send(false); return };
                    let Ok(gtk_window) = window.gtk_window() else { let _ = tx.send(false); return };
                    use gtk::glib::object::ObjectType;
                    let Some(xid) = nuvio_player::window_xid(gtk_window.as_ptr() as isize) else {
                        let _ = tx.send(false);
                        return;
                    };
                    let state = h.state::<crate::AppState>();
                    let ok = state.with_player(|p| {
                        if mode == "alpha" {
                            p.composite_overlay(xid);
                        } else {
                            p.attach_overlay(xid);
                        }
                        Ok(())
                    }).is_ok();
                    let _ = tx.send(ok);
                });
                if rx.recv_timeout(std::time::Duration::from_millis(500)).unwrap_or(false) {
                    break;
                }
            }
        });
    }
    // The page may have loaded after the session was set; hand it over once more.
    let session = SESSION.lock().expect("overlay session").clone();
    emit_session(app, &session);
    Ok(())
}

/// Destroys the window without touching the mirrored session.
fn destroy_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(LABEL) {
        let _ = window.destroy();
    }
}

pub fn close(app: &AppHandle) {
    *SESSION.lock().expect("overlay session") = None;
    // Stop compositing (and unredirect the controls window) while it still exists.
    #[cfg(not(windows))]
    {
        let state = app.state::<crate::AppState>();
        let _ = state.with_player(|p| {
            p.stop_composite();
            Ok(())
        });
    }
    destroy_window(app);
}

/// Main window → controls window: the current player session (null = nothing playing).
#[tauri::command]
pub async fn player_overlay_sync(app: AppHandle, session: Option<serde_json::Value>) -> Result<(), String> {
    if !mode_requested() && !probe_requested() {
        return Ok(());
    }
    *SESSION.lock().expect("overlay session") = session.clone();
    let has_session = session.is_some();
    crate::selftest::on_main(&app, move |app| {
        if has_session {
            if app.get_webview_window(LABEL).is_none() {
                open(app)?;
            } else {
                emit_session(app, &session);
            }
        } else {
            close(app);
        }
        Ok::<(), String>(())
    })
}

/// `true` when the dedicated controls window is enabled for this run.
#[tauri::command]
pub fn player_overlay_mode() -> bool {
    mode_requested() || std::env::var("NUVIO_OVERLAY_TEST").ok().as_deref() == Some("1")
}

/// Which technique the caller asked for: `"alpha"` (XComposite + overlay-add) or `"cut"`.
#[tauri::command]
pub fn player_overlay_technique() -> String {
    match std::env::var("NUVIO_OVERLAY_MODE").ok().as_deref() {
        Some("alpha") => "alpha".into(),
        _ => "cut".into(),
    }
}

/// Current mirrored session (the controls page asks for it on mount, so a late page load does not
/// miss the event emitted when the window opened).
#[tauri::command]
pub fn player_overlay_session() -> Option<serde_json::Value> {
    SESSION.lock().expect("overlay session").clone()
}

/// Deterministic test session (used by `NUVIO_OVERLAY_TEST`).
pub fn set_test_session() {
    *SESSION.lock().expect("overlay session") = Some(serde_json::json!({
        "title": "Overlay test",
        "subtitle": "local clip",
        "view": "full",
        "returnTo": null
    }));
}

/// Opens the controls window without a session (probe).
#[tauri::command]
pub fn player_overlay_probe(app: AppHandle) -> Result<(), String> {
    open(&app)
}

#[tauri::command]
pub fn player_overlay_close(app: AppHandle) {
    close(&app);
}

/// Starts/stops compositing the controls window over the video (Linux/X11). No-op elsewhere.
#[cfg(not(windows))]
#[tauri::command]
pub fn player_composite_source(state: tauri::State<'_, crate::AppState>, xid: isize) -> Result<(), String> {
    state.with_player(|p| {
        p.composite_overlay(xid);
        Ok(())
    })
}

#[cfg(windows)]
#[tauri::command]
pub fn player_composite_source(_xid: isize) -> Result<(), String> {
    Ok(())
}
