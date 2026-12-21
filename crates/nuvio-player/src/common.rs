//! Types and libmpv plumbing shared by the non-Windows player backends (`linux.rs`, `macos.rs`).
//! Nothing in this module touches X11, Wayland, GTK, AppKit or Win32.

use crate::levels::{Enhancement, Motion};
use crate::mpv::*;
use crate::picture::Picture;
use crate::visuals::{apply_visuals, VisualsState};
use crate::PlayerError;
use serde::{Deserialize, Serialize};
use std::ffi::{c_char, c_int, CStr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Decoder preference, as `decoderPriority` in the original app (0 / 1 / 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DecoderPriority {
    HardwareOnly,
    #[default]
    HardwarePreferred,
    SoftwareOnly,
}

/// Per-session video configuration (the original player's settings).
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VideoConfig {
    pub decoder_priority: DecoderPriority,
    pub nvidia_rtx_super_resolution: bool,
    pub nvidia_rtx_hdr: bool,
    pub motion: Motion,
    pub enhancement: Enhancement,
    pub picture: Picture,
    pub audio_passthrough: bool,
    pub subtitle_codepage: String,
    pub cache_on_disk: bool,
}

/// What to play.
#[derive(Debug, Clone)]
pub struct LoadRequest {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub start_seconds: f64,
    pub paused: bool,
    pub video: VideoConfig,
    pub audio_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ResizeMode {
    #[default]
    Fit,
    Fill,
    Zoom,
    Stretch,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SubtitleStyle {
    pub text_color: String,
    pub background_color: String,
    pub outline_color: String,
    pub outline_enabled: bool,
    pub outline_width: f64,
    pub bold: bool,
    pub font_size_sp: f64,
    pub bottom_offset: i64,
    pub strip_sdh: bool,
    pub use_libass: bool,
    pub override_ass: bool,
    pub italic: bool,
    pub spacing: f64,
    pub blur: f64,
    pub align: String,
    pub font: String,
    pub fonts_dir: Option<String>,
    pub shadow_enabled: bool,
    pub shadow_opacity: i64,
    pub shadow_size: f64,
}

impl Default for SubtitleStyle {
    fn default() -> Self {
        Self {
            text_color: "#FFFFFFFF".into(),
            background_color: "#00000000".into(),
            outline_color: "#FF000000".into(),
            outline_enabled: true,
            outline_width: 2.0,
            bold: false,
            font_size_sp: 18.0,
            bottom_offset: 20,
            strip_sdh: false,
            use_libass: false,
            override_ass: false,
            italic: false,
            spacing: 0.0,
            blur: 0.0,
            align: "center".into(),
            font: String::new(),
            fonts_dir: None,
            shadow_enabled: false,
            shadow_opacity: 0,
            shadow_size: 0.0,
        }
    }
}

impl SubtitleStyle {
    pub fn mpv_font_size(&self) -> f64 { (self.font_size_sp * 3.0).clamp(18.0, 96.0) }
    pub fn mpv_sub_pos(&self) -> i64 { (100 - self.bottom_offset / 2).clamp(0, 150) }
    pub fn mpv_outline_size(&self) -> f64 { if self.outline_enabled { self.outline_width.clamp(0.0, 8.0) } else { 0.0 } }
    pub fn mpv_shadow_color(&self) -> String {
        let alpha = if self.shadow_enabled { (self.shadow_opacity.clamp(0, 100) * 255 / 100) as u8 } else { 0 };
        format!("#{alpha:02X}000000")
    }
    pub fn mpv_shadow_offset(&self) -> f64 { if self.shadow_enabled { self.shadow_size } else { 0.0 } }
}

pub const SUBTITLE_DELAY_LIMIT_MS: i64 = 60_000;
pub const AUDIO_DELAY_LIMIT_MS: i64 = 60_000;
pub const SPEED_MIN: f64 = 0.25;
pub const SPEED_MAX: f64 = 4.0;
pub const VOLUME_MAX: f64 = 200.0;

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub id: i64,
    pub kind: String,
    pub title: Option<String>,
    pub lang: Option<String>,
    pub codec: Option<String>,
    pub selected: bool,
    pub external: bool,
    pub default: bool,
    pub forced: bool,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Chapter { pub time: f64, pub title: String }

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlayerSnapshot {
    pub session: u64,
    pub loaded: bool,
    pub ended: bool,
    pub paused: bool,
    pub buffering: bool,
    pub time_pos: f64,
    pub duration: f64,
    pub cache_seconds: f64,
    pub volume: f64,
    pub mute: bool,
    pub speed: f64,
    pub sub_delay_ms: i64,
    /// Subtitle timing speed (`sub-speed`): 1 except after a sync found another frame rate.
    pub sub_speed: f64,
    /// Text of the hidden secondary subtitle track (`secondary-sub-text`), for sync-by-ear
    /// reference listening; empty when there is none.
    pub secondary_sub_text: String,
    /// Playback position when `secondary_sub_text` last changed (stamped by the event loop,
    /// so line timing does not depend on how often snapshots are polled).
    pub secondary_sub_since: f64,
    pub audio_delay_ms: i64,
    pub sub_visible: bool,
    pub hwdec_current: Option<String>,
    pub video_codec: Option<String>,
    pub width: i64,
    pub height: i64,
    pub display_width: i64,
    pub display_height: i64,
    pub fps: f64,
    /// Monitor refresh reported by mpv; 0 when unknown.
    pub display_fps: f64,
    pub display_rate: f64,
    pub av_sync: f64,
    pub dropped_frames: i64,
    pub decoder_dropped_frames: i64,
    pub aid: Option<String>,
    pub sid: Option<String>,
    pub tracks: Vec<Track>,
    pub chapters: Vec<Chapter>,
    pub picture_in_picture: bool,
    pub motion: Motion,
    pub enhancement: Enhancement,
    pub picture: Picture,
    pub auto_changes: u32,
    pub auto_reason: Option<&'static str>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum PlayerCommand {
    SetPaused { paused: bool },
    TogglePause,
    Seek { seconds: f64, relative: bool },
    SetVolume { volume: f64 },
    SetMute { mute: bool },
    SetSpeed { speed: f64 },
    SetAudioTrack { id: String },
    /// `"no"`, `"auto"` or a track id. Needed after a render context is recreated: mpv
    /// uninitializes the video output on release and drops the video track (`vid=no`).
    SetVideoTrack { id: String },
    SetAudioLanguages { languages: Vec<String> },
    SetSubtitleTrack { id: String },
    /// Hidden secondary subtitle track for reference listening: `Some(id)` puts that embedded
    /// track on as secondary (invisible, zero delay); `None` takes it off.
    SetSecondarySubtitle { id: Option<String> },
    AddSubtitle { url: String, #[serde(default)] title: Option<String>, #[serde(default)] lang: Option<String> },
    RemoveExternalSubtitles { select_id: Option<i64> },
    SetSubtitleVisible { visible: bool },
    SetSubtitleDelay { ms: i64 },
    SetSubtitleSpeed { speed: f64 },
    SetAudioDelay { ms: i64 },
    SetAudioAmplification { db: i64 },
    SetAudioDownmix { layout: String },
    SetBuffer { max_seconds: f64, back_seconds: f64, max_bytes: i64, back_bytes: i64 },
    FrameStep { back: bool },
    ApplySubtitleStyle { style: SubtitleStyle },
    SetResizeMode { mode: ResizeMode },
    SetMotion { motion: Motion },
    SetEnhancement { enhancement: Enhancement },
    SetPicture { picture: Picture },
    SetCompare { active: bool },
}

pub type SnapshotSink = Arc<dyn Fn(&PlayerSnapshot) + Send + Sync>;

pub(crate) const OBSERVED: &[(u64, &str, c_int)] = &[
    (1, "time-pos", FORMAT_DOUBLE),
    (2, "duration", FORMAT_DOUBLE),
    (3, "pause", FORMAT_FLAG),
    (4, "paused-for-cache", FORMAT_FLAG),
    (5, "demuxer-cache-duration", FORMAT_DOUBLE),
    (6, "volume", FORMAT_DOUBLE),
    (7, "mute", FORMAT_FLAG),
    (8, "hwdec-current", FORMAT_STRING),
    (9, "video-codec", FORMAT_STRING),
    (10, "width", FORMAT_INT64),
    (11, "height", FORMAT_INT64),
    (12, "estimated-vf-fps", FORMAT_DOUBLE),
    (13, "frame-drop-count", FORMAT_INT64),
    (14, "decoder-frame-drop-count", FORMAT_INT64),
    (15, "aid", FORMAT_STRING),
    (16, "sid", FORMAT_STRING),
    (17, "track-list", FORMAT_NONE),
    (18, "eof-reached", FORMAT_FLAG),
    (19, "speed", FORMAT_DOUBLE),
    (20, "sub-delay", FORMAT_DOUBLE),
    (21, "audio-delay", FORMAT_DOUBLE),
    (22, "sub-visibility", FORMAT_FLAG),
    (23, "avsync", FORMAT_DOUBLE),
    (24, "video-out-params/dw", FORMAT_INT64),
    (25, "video-out-params/dh", FORMAT_INT64),
    (26, "estimated-display-fps", FORMAT_DOUBLE),
    (27, "display-fps", FORMAT_DOUBLE),
    (28, "secondary-sub-text", FORMAT_STRING),
    (29, "sub-speed", FORMAT_DOUBLE),
];

pub(crate) const EMIT_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AppliedSubtitleStyle {
    pub(crate) use_libass: bool,
    pub(crate) text_color: String,
    pub(crate) background_color: String,
    pub(crate) outline_color: String,
    pub(crate) outline_size: f64,
    pub(crate) bold: bool,
    pub(crate) font_size: f64,
    pub(crate) position: i64,
    pub(crate) strip_sdh: bool,
}

pub(crate) fn http_header_lines(headers: &[(String, String)]) -> Vec<String> {
    headers
        .iter()
        .filter_map(|(name, value)| {
            let (name, value) = (name.trim(), value.trim());
            (!name.is_empty() && !value.is_empty()).then(|| format!("{name}: {value}"))
        })
        .collect()
}

pub(crate) fn load_options(request: &LoadRequest) -> String {
    let mut options = Vec::new();
    if request.start_seconds > 0.0 {
        options.push(format!("start={:.3}", request.start_seconds));
    }
    options.join(",")
}

/// `mpvPlaybackSource`: separate video + audio (YouTube trailers/streams) are combined in an
/// mpv EDL source. Passing the audio URL as an `audio-files` loadfile option split URLs at `:`
/// (the first part `https` was opened as a file), which played the video silently.
pub(crate) fn playback_source(video_url: &str, audio_url: Option<&str>) -> String {
    let video = video_url.trim();
    let Some(audio) = audio_url.map(str::trim).filter(|audio| !audio.is_empty()) else {
        return video.to_string();
    };
    if audio == video {
        return video.to_string();
    }
    let entry = |source: &str| format!("!no_clip;%{}%{}", source.len(), source);
    format!("edl://{};!new_stream;{}", entry(video), entry(audio))
}

/// Shared subtitle styling for libmpv render-API backends.
pub(crate) fn apply_subtitle_style_to(
    mpv: &Mpv,
    applied: &Mutex<Option<AppliedSubtitleStyle>>,
    style: &SubtitleStyle,
) -> Result<(), PlayerError> {
    let next = AppliedSubtitleStyle {
        use_libass: style.use_libass,
        text_color: Some(style.text_color.clone()).filter(|c| !c.is_empty()).unwrap_or_else(|| "#FFFFFFFF".into()),
        background_color: Some(style.background_color.clone()).filter(|c| !c.is_empty()).unwrap_or_else(|| "#00000000".into()),
        outline_color: Some(style.outline_color.clone()).filter(|c| !c.is_empty()).unwrap_or_else(|| "#FF000000".into()),
        outline_size: style.mpv_outline_size(),
        bold: style.bold,
        font_size: style.mpv_font_size(),
        position: style.mpv_sub_pos(),
        strip_sdh: style.strip_sdh,
    };
    let mut slot = applied.lock().expect("style lock");
    let prev = slot.as_ref();
    let mode_changed = prev.is_none_or(|p| p.use_libass != next.use_libass);
    let changed = |f: fn(&AppliedSubtitleStyle, &AppliedSubtitleStyle) -> bool| mode_changed || prev.is_none_or(|p| f(p, &next));
    if mode_changed {
        mpv.set_property("sub-ass-override", "no")?;
        mpv.command(&["change-list", "sub-ass-style-overrides", "clr", ""])?;
    }
    if changed(|p, n| p.font_size != n.font_size) {
        mpv.set_property_f64("sub-scale", 1.0)?;
        mpv.set_property_f64("sub-font-size", next.font_size)?;
    }
    if changed(|p, n| p.position != n.position) { mpv.set_property("sub-pos", &next.position.to_string())?; }
    if changed(|p, n| p.text_color != n.text_color) { mpv.set_property("sub-color", &next.text_color)?; }
    if changed(|p, n| p.background_color != n.background_color) {
        mpv.set_property("sub-back-color", &next.background_color)?;
        let border = if next.background_color.starts_with("#00") { "outline-and-shadow" } else { "background-box" };
        mpv.set_property("sub-border-style", border)?;
    }
    if changed(|p, n| p.outline_color != n.outline_color) { mpv.set_property("sub-outline-color", &next.outline_color)?; }
    if changed(|p, n| p.bold != n.bold) { mpv.set_property("sub-bold", if next.bold { "yes" } else { "no" })?; }
    if changed(|p, n| p.outline_size != n.outline_size) { mpv.set_property_f64("sub-outline-size", next.outline_size)?; }
    if prev.is_none_or(|p| p.strip_sdh != next.strip_sdh) {
        let flag = if next.strip_sdh { "yes" } else { "no" };
        mpv.set_property("sub-filter-sdh", flag)?;
        mpv.set_property("sub-filter-sdh-harder", flag)?;
    }
    *slot = Some(next);
    drop(slot);
    if let Some(dir) = style.fonts_dir.as_deref().filter(|d| !d.is_empty()) {
        mpv.set_property("sub-fonts-dir", dir)?;
    }
    mpv.set_property("sub-font", &style.font)?;
    mpv.set_property("sub-shadow-color", &style.mpv_shadow_color())?;
    mpv.set_property_f64("sub-shadow-offset", style.mpv_shadow_offset())
}

/// mpv shader cache location: `~/Library/Caches` on macOS, XDG cache on Linux.
pub(crate) fn shader_cache_dir() -> Option<String> {
    #[cfg(target_os = "macos")]
    let base = std::path::PathBuf::from(std::env::var_os("HOME")?).join("Library").join("Caches");
    #[cfg(not(target_os = "macos"))]
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".cache")))?;
    let dir = base.join("NuvioNextGen").join("mpv-shaders");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.to_string_lossy().into_owned())
}

pub(crate) fn read_tracks(mpv: &Mpv) -> Vec<Track> {
    let count = mpv.get_i64("track-list/count").unwrap_or(0);
    (0..count)
        .map(|i| {
            let p = |field: &str| mpv.get_string(&format!("track-list/{i}/{field}"));
            let f = |field: &str| mpv.get_flag(&format!("track-list/{i}/{field}")).unwrap_or(false);
            Track {
                id: mpv.get_i64(&format!("track-list/{i}/id")).unwrap_or(-1),
                kind: p("type").unwrap_or_default(),
                title: p("title"),
                lang: p("lang"),
                codec: p("codec"),
                selected: f("selected"),
                external: f("external"),
                default: f("default"),
                forced: f("forced"),
            }
        })
        .collect()
}

pub(crate) fn error_text(code: i32) -> String {
    // MPV_ERROR_* of client.h 2.5 (the numeric order changed in older releases).
    match code {
        -13 => "loading failed (network, format or protocol)".into(),
        -14 => "audio output initialization failed".into(),
        -15 => "video output initialization failed".into(),
        -16 => "nothing to play (no audio or video stream)".into(),
        -17 => "unsupported or unknown format".into(),
        -18 => "not supported".into(),
        -19 => "not implemented".into(),
        other => format!("playback failed (mpv error {other})"),
    }
}

pub(crate) fn event_loop(
    mpv: Arc<Mpv>,
    stop: Arc<AtomicBool>,
    snapshot: Arc<Mutex<PlayerSnapshot>>,
    sink: SnapshotSink,
    visuals: Arc<Mutex<VisualsState>>,
) {
    let mut last_emit = Instant::now() - EMIT_INTERVAL;
    let mut dirty = false;
    while !stop.load(Ordering::SeqCst) {
        let mut reapply_visuals = false;
        // SAFETY: this thread is the only one waiting for events on this handle.
        let event = unsafe { &*mpv.wait_event(0.25) };
        let mut urgent = false;
        {
            let mut s = snapshot.lock().expect("snapshot lock");
            match event.event_id {
                EVENT_NONE => {}
                EVENT_SHUTDOWN => break,
                EVENT_START_FILE => {
                    s.loaded = false;
                    s.ended = false;
                    s.error = None;
                    urgent = true;
                }
                EVENT_FILE_LOADED | EVENT_VIDEO_RECONFIG | EVENT_PLAYBACK_RESTART => {
                    if event.event_id == EVENT_FILE_LOADED { s.loaded = true; reapply_visuals = true; }
                    urgent = true;
                }
                EVENT_END_FILE if !event.data.is_null() => {
                    // SAFETY: END_FILE carries an mpv_event_end_file.
                    let end = unsafe { &*(event.data as *const MpvEventEndFile) };
                    match end.reason {
                        END_FILE_EOF => s.ended = true,
                        END_FILE_ERROR => s.error = Some(error_text(end.error)),
                        _ => {}
                    }
                    urgent = true;
                }
                EVENT_PROPERTY_CHANGE if !event.data.is_null() => {
                    // SAFETY: PROPERTY_CHANGE carries an mpv_event_property.
                    let prop = unsafe { &*(event.data as *const MpvEventProperty) };
                    let name = unsafe { CStr::from_ptr(prop.name) }.to_string_lossy();
                    let f64v = || (prop.format == FORMAT_DOUBLE && !prop.data.is_null()).then(|| unsafe { *(prop.data as *const f64) });
                    let i64v = || (prop.format == FORMAT_INT64 && !prop.data.is_null()).then(|| unsafe { *(prop.data as *const i64) });
                    let flag = || (prop.format == FORMAT_FLAG && !prop.data.is_null()).then(|| unsafe { *(prop.data as *const i32) } != 0);
                    let string = || {
                        (prop.format == FORMAT_STRING && !prop.data.is_null()).then(|| unsafe {
                            CStr::from_ptr(*(prop.data as *const *const c_char)).to_string_lossy().into_owned()
                        })
                    };
                    match name.as_ref() {
                        "time-pos" => s.time_pos = f64v().unwrap_or(0.0),
                        "duration" => s.duration = f64v().unwrap_or(0.0),
                        "pause" => { s.paused = flag().unwrap_or(false); urgent = true; }
                        "paused-for-cache" => { s.buffering = flag().unwrap_or(false); urgent = true; }
                        "demuxer-cache-duration" => s.cache_seconds = f64v().unwrap_or(0.0),
                        "volume" => { s.volume = f64v().unwrap_or(0.0); urgent = true; }
                        "mute" => { s.mute = flag().unwrap_or(false); urgent = true; }
                        "speed" => { s.speed = f64v().unwrap_or(1.0); urgent = true; }
                        "sub-delay" => { s.sub_delay_ms = (f64v().unwrap_or(0.0) * 1000.0).round() as i64; urgent = true; }
                        "sub-speed" => { s.sub_speed = f64v().unwrap_or(1.0); urgent = true; }
                        "secondary-sub-text" => {
                            let new_text = string().unwrap_or_default();
                            if new_text != s.secondary_sub_text {
                                s.secondary_sub_since = s.time_pos;
                                s.secondary_sub_text = new_text;
                            }
                            urgent = true;
                        }
                        "audio-delay" => { s.audio_delay_ms = (f64v().unwrap_or(0.0) * 1000.0).round() as i64; urgent = true; }
                        "sub-visibility" => { s.sub_visible = flag().unwrap_or(true); urgent = true; }
                        "avsync" => s.av_sync = f64v().unwrap_or(0.0),
                        "hwdec-current" => s.hwdec_current = string(),
                        "video-codec" => s.video_codec = string(),
                        "width" => s.width = i64v().unwrap_or(0),
                        "height" => s.height = i64v().unwrap_or(0),
                        "video-out-params/dw" => s.display_width = i64v().unwrap_or(0),
                        "video-out-params/dh" => s.display_height = i64v().unwrap_or(0),
                        "estimated-vf-fps" => s.fps = f64v().unwrap_or(0.0),
                        "estimated-display-fps" => s.display_fps = f64v().unwrap_or(0.0),
                        "display-fps" => s.display_rate = f64v().unwrap_or(0.0),
                        "frame-drop-count" => s.dropped_frames = i64v().unwrap_or(0),
                        "decoder-frame-drop-count" => s.decoder_dropped_frames = i64v().unwrap_or(0),
                        "aid" => { s.aid = string(); urgent = true; }
                        "sid" => { s.sid = string(); urgent = true; }
                        "track-list" => { s.tracks = read_tracks(&mpv); urgent = true; }
                        "eof-reached" => { if flag() == Some(true) { s.ended = true; urgent = true; } }
                        _ => {}
                    }
                }
                _ => {}
            }
            if event.event_id != EVENT_NONE { dirty = true; }
            if dirty && (urgent || last_emit.elapsed() >= EMIT_INTERVAL) {
                sink(&s);
                last_emit = Instant::now();
                dirty = false;
            }
        }
        if reapply_visuals && !stop.load(Ordering::SeqCst) {
            // The video's size is known now: shaders that depend on it can be chosen.
            if let Ok(mut state) = visuals.lock() {
                if let Err(error) = apply_visuals(&mpv, &mut state) {
                    eprintln!("[player] visuals: {error}");
                }
            }
        }
    }
}
