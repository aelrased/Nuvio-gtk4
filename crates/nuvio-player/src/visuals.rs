//! Image improvement shared by the Linux render path and the Windows GTK4 headless path.
//!
//! The Windows Tauri path uses `enhance::Tuner` (with its per-frame watchdog); the render-API
//! paths use this state directly — no window measurements, the same mpv properties and shaders.

use crate::levels::Enhancement;
use crate::mpv::Mpv;
use crate::picture::{self, Picture, MAX_ANIME_WIDTH, MOVIES, TUNED};
use crate::PlayerError;

/// What "Melhorar imagem" has changed; shared with the event thread so a file load re-applies it
/// once the video's size is known.
pub(crate) struct VisualsState {
    pub(crate) base: Vec<(&'static str, String)>,
    pub(crate) enhancement: Enhancement,
    pub(crate) picture: Picture,
    pub(crate) compare: bool,
    pub(crate) loaded: Vec<String>,
}

pub(crate) fn visual_state(mpv: &Mpv, enhancement: Enhancement, picture: Picture) -> VisualsState {
    let base = TUNED
        .iter()
        .filter_map(|&name| mpv.get_string(name).map(|value| (name, value)))
        .collect();
    VisualsState {
        base,
        enhancement,
        picture,
        compare: false,
        loaded: Vec::new(),
    }
}

/// Writes the Anime4K/effect shaders and every tuned mpv option, like the Windows `Tuner` does
/// without its watchdog (no per-frame measurements on the render path).
pub(crate) fn apply_visuals(mpv: &Mpv, state: &mut VisualsState) -> Result<(), PlayerError> {
    let size = mpv.get_i64("width").zip(mpv.get_i64("height"));
    let plain = state.compare || size.is_some_and(|(width, _)| width > MAX_ANIME_WIDTH);
    let weight = state.enhancement.weight().filter(|_| !plain);
    let list = if plain {
        Vec::new()
    } else {
        // A cropped 1920x800 is still 1080p.
        picture::chain(&state.picture, weight, size.map(|(width, height)| height.max(width * 9 / 16)))
    };
    let names: Vec<String> = list.iter().map(|(name, _)| name.clone()).collect();
    if names != state.loaded {
        let files = picture::write_shaders(&list).map_err(|e| PlayerError::Mpv(format!("shader file: {e}")))?;
        mpv.command(&["change-list", "glsl-shaders", "clr", ""])?;
        for file in &files {
            mpv.command(&["change-list", "glsl-shaders", "append", file])?;
        }
        state.loaded = names;
    }
    let mut values: Vec<(&'static str, String)> = state.base.clone();
    let mut put = |name: &'static str, value: String| match values.iter_mut().find(|(n, _)| *n == name) {
        Some(slot) => slot.1 = value,
        None => values.push((name, value)),
    };
    if !state.compare {
        if state.enhancement == Enhancement::Movies {
            for (name, value) in MOVIES {
                put(name, (*value).to_string());
            }
        }
        for (name, value) in state.picture.debanding().into_iter().flatten() {
            put(name, value.to_string());
        }
        for (name, value) in state.picture.colors() {
            put(name, value.to_string());
        }
    }
    for (name, value) in &values {
        mpv.set_property(name, value)?;
    }
    Ok(())
}
