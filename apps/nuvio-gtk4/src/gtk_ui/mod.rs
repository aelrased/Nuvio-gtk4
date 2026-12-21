pub mod artwork;
pub mod avatar;
pub mod components;
pub mod i18n;
pub mod image_loader;
pub mod keynav;
pub mod pin_dialog;
pub mod player;
pub mod player_menus;
pub mod preview_player;
pub mod screens;
pub mod sidebar;
pub mod trailer_popup;
pub mod util;
pub mod xtream;

use gtk4::prelude::*;

/// UI scale for the stylesheet and the hand-set widget sizes. The web UI was designed at a denser
/// scale than GTK's default; `NUVIO_GTK_SCALE` overrides it (1.0 = original sizes).
/// GTK already follows the Windows display scaling (e.g. 175% on a 2560×1600 screen), so adding
/// another factor double-scales the whole UI. Keep 1.0 on both platforms; `NUVIO_GTK_SCALE`
/// overrides it for users who want denser or larger text.
fn platform_default_scale() -> f64 {
    // Windows uses 1.5 (the original GTK3/Linux appearance on a 175% 2560×1600 screen);
    // Linux and macOS keep 1.0 and follow the display's own scaling. `NUVIO_GTK_SCALE` overrides.
    #[cfg(windows)]
    {
        1.5
    }
    #[cfg(not(windows))]
    {
        1.0
    }
}

pub(crate) fn ui_scale() -> f64 {
    static SCALE: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    *SCALE.get_or_init(|| {
        std::env::var("NUVIO_GTK_SCALE")
            .ok()
            .and_then(|value| value.trim().parse::<f64>().ok())
            .filter(|scale| *scale >= 0.5 && *scale <= 4.0)
            .unwrap_or_else(platform_default_scale)
    })
}

/// Scales a design size used in `set_size_request`/`width_request`/`height_request`.
/// Negative values mean "natural size" and are kept as-is.
pub(crate) fn px(value: i32) -> i32 {
    if value < 0 {
        value
    } else {
        (value as f64 * ui_scale()).round() as i32
    }
}

/// Multiplies every `px` length in the stylesheet (font sizes, paddings, radii, widths…), so the
/// whole UI follows one scale instead of editing hundreds of rules.
fn scale_css(css: &str, factor: f64) -> String {
    if (factor - 1.0).abs() < f64::EPSILON {
        return css.to_string();
    }
    let chars: Vec<char> = css.chars().collect();
    let mut out = String::with_capacity(css.len() + css.len() / 4);
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == 'p' && chars.get(i + 1) == Some(&'x') {
            let out_chars: Vec<char> = out.chars().collect();
            let mut start = out_chars.len();
            while start > 0 {
                let ch = out_chars[start - 1];
                if ch.is_ascii_digit() || ch == '.' || ch == '-' || ch == '+' {
                    start -= 1;
                } else {
                    break;
                }
            }
            if start < out_chars.len() {
                let number: String = out_chars[start..].iter().collect();
                if let Ok(value) = number.parse::<f64>() {
                    let scaled = value * factor;
                    let text = if (scaled - scaled.round()).abs() < 0.001 {
                        format!("{}", scaled.round() as i64)
                    } else {
                        format!("{scaled:.2}")
                    };
                    out = out_chars[..start].iter().collect();
                    out.push_str(&text);
                    out.push_str("px");
                    i += 2;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

pub fn load_css() {
    // The whole palette is dark; on Windows GTK otherwise follows a light system theme, which
    // leaves default button gradients light under our light text (the Sources rows were unreadable).
    // Linux keeps its existing theme behaviour.
    #[cfg(any(windows, target_os = "macos"))]
    if let Some(settings) = gtk4::Settings::default() {
        settings.set_gtk_application_prefer_dark_theme(true);
    }

    let scale = ui_scale();
    if std::env::var_os("NUVIO_GTK_DIAG").is_some() {
        eprintln!("[gtk4][diag] ui scale={scale:.2}");
    }
    let css = scale_css(include_str!("style.css"), scale);
    let provider = gtk4::CssProvider::new();
    provider.load_from_string(&css);
    if let Some(display) = gdk4::Display::default() {
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
    image_loader::cleanup_cache();
}
