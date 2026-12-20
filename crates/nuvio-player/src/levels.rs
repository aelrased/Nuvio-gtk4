//! Enhancement and motion levels shared by the Windows (D3D11) and Linux (libmpv render)
//! backends. The actual shader list and tuned mpv options live in `picture.rs`.

use crate::picture::Weight;
use serde::{Deserialize, Serialize};

/// Motion interpolation (Windows backend drives display-sync; Linux uses the same mpv options).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Motion {
    #[default]
    Off,
    /// Even cadence, the original look.
    Steady,
    /// Neighboring frames blended up to the monitor's refresh rate.
    Fluid,
}

/// Image enhancement level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Enhancement {
    #[default]
    Off,
    Movies,
    AnimeFast,
    AnimeQuality,
}

impl Motion {
    pub fn name(self) -> &'static str {
        match self {
            Motion::Off => "off",
            Motion::Steady => "steady",
            Motion::Fluid => "fluid",
        }
    }

    pub fn from_name(name: &str) -> Self {
        [Motion::Steady, Motion::Fluid]
            .into_iter()
            .find(|m| m.name() == name)
            .unwrap_or_default()
    }

    /// Every level sets every property, so switching never leaves values of the previous one.
    pub(crate) fn properties(self) -> [(&'static str, &'static str); 4] {
        let (sync, interpolation, tscale, threshold) = match self {
            Motion::Off => ("audio", "no", "oversample", "0.01"),
            Motion::Steady => ("display-resample", "yes", "oversample", "0.01"),
            // -1: blend also when the monitor rate is a multiple of the video's.
            Motion::Fluid => ("display-resample", "yes", "mitchell", "-1"),
        };
        [
            ("video-sync", sync),
            ("interpolation", interpolation),
            ("tscale", tscale),
            ("interpolation-threshold", threshold),
        ]
    }
}

impl Enhancement {
    pub fn name(self) -> &'static str {
        match self {
            Enhancement::Off => "off",
            Enhancement::Movies => "movies",
            Enhancement::AnimeFast => "animeFast",
            Enhancement::AnimeQuality => "animeQuality",
        }
    }

    pub fn from_name(name: &str) -> Self {
        [Enhancement::Movies, Enhancement::AnimeFast, Enhancement::AnimeQuality]
            .into_iter()
            .find(|e| e.name() == name)
            .unwrap_or_default()
    }

    /// The level the watchdog falls back to.
    pub(crate) fn step_down(self) -> Self {
        match self {
            Enhancement::AnimeQuality => Enhancement::AnimeFast,
            _ => Enhancement::Off,
        }
    }

    pub(crate) fn weight(self) -> Option<Weight> {
        match self {
            Enhancement::AnimeFast => Some(Weight::Fast),
            Enhancement::AnimeQuality => Some(Weight::Quality),
            Enhancement::Off | Enhancement::Movies => None,
        }
    }
}
