//! macOS player backend, independent of X11/Wayland and Win32.
//!
//! GTK4's `GLArea` owns the OpenGL context on Quartz; libmpv only needs an initialized core with
//! `vo=libmpv` and a render context created by [`crate::render_gl::MpvGlContext`] on the GL
//! thread. Audio goes through CoreAudio/AVFoundation and hardware decoding through VideoToolbox,
//! using the same options as NuvioDesktop's macOS player bridge.

use crate::common::*;
use crate::mpv::*;
use crate::visuals::{apply_visuals, visual_state, VisualsState};
use crate::PlayerError;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

fn startup_options(video: &VideoConfig) -> Vec<(String, String)> {
    let mut o: Vec<(String, String)> = Vec::new();
    let mut set = |k: &str, v: &str| o.push((k.to_string(), v.to_string()));
    set("config", "no");
    set("terminal", "no");
    set("osc", "no");
    set("osd-level", "1");
    set("input-default-bindings", "yes");
    set("input-vo-keyboard", "no");
    set("input-cursor", "yes");
    set("cursor-autohide", "no");
    set("keep-open", "yes");
    set("idle", "yes");
    set("volume-max", "200");
    set("vo", "libmpv");
    set("force-window", "no");
    set("background", "color");
    set("background-color", "#000000");
    set("ao", "avfoundation,coreaudio,");
    set("audio-channels", "auto");
    set("stop-playback-on-init-failure", "no");
    if video.audio_passthrough {
        set("audio-spdif", "ac3,eac3,dts,dts-hd,truehd");
        if let Ok(device) = std::env::var("NUVIO_MPV_AUDIO_DEVICE") {
            let device = device.trim();
            if !device.is_empty() {
                set("audio-device", device);
            }
        }
    }
    if !video.subtitle_codepage.trim().is_empty() {
        set("sub-codepage", video.subtitle_codepage.trim());
    }
    set("hwdec", "auto");
    set("gpu-hwdec-interop", "auto");
    set("hwdec-codecs", "all");
    set("target-colorspace-hint", "yes");
    set("target-colorspace-hint-mode", "source");
    match video.decoder_priority {
        DecoderPriority::HardwareOnly => {
            set("vd-lavc-software-fallback", "no");
        }
        DecoderPriority::SoftwareOnly => {
            set("hwdec", "no");
            set("vd-lavc-software-fallback", "yes");
        }
        DecoderPriority::HardwarePreferred => set("vd-lavc-software-fallback", "yes"),
    }
    set("vd-lavc-threads", "0");
    set("tone-mapping", "bt.2390");
    set("dither-depth", "auto");
    set("deband", "yes");
    set("scale", "spline36");
    set("cscale", "spline36");
    set("demuxer-max-bytes", "150MiB");
    set("demuxer-max-back-bytes", "50MiB");
    set("demuxer-seekable-cache", "yes");
    set("stream-lavf-o", "reconnect=1,reconnect_streamed=1,reconnect_on_network_error=1,reconnect_on_http_error=%23%408,429,500,502,503,504,reconnect_delay_max=15");
    if let Some(dir) = shader_cache_dir() {
        set("gpu-shader-cache-dir", &dir);
    }
    set("video-timing-offset", "0.050");
    o
}

/// One mpv core rendered through the GTK4 GLArea render API on macOS.
pub struct Player {
    mpv: Option<Arc<Mpv>>,
    stop: Arc<AtomicBool>,
    events: Option<JoinHandle<()>>,
    snapshot: Arc<Mutex<PlayerSnapshot>>,
    visuals: Arc<Mutex<VisualsState>>,
    applied_style: Mutex<Option<AppliedSubtitleStyle>>,
    resize_mode: Mutex<ResizeMode>,
}

impl Player {
    /// Opens mpv with `vo=libmpv` and no window surface of its own.
    ///
    /// It does **not** load `request.url`: create the `MpvGlContext` first (with the GL context
    /// current), then call `load()`. Loading before the render context exists makes mpv fail to
    /// initialize video.
    pub fn open_headless(
        api: Arc<MpvApi>,
        session: u64,
        request: &LoadRequest,
        sink: SnapshotSink,
    ) -> Result<Self, PlayerError> {
        let mpv = Arc::new(Mpv::create(api)?);
        for (name, value) in startup_options(&request.video) {
            mpv.set_option(&name, &value)?;
        }
        let headers = http_header_lines(&request.headers);
        if !headers.is_empty() {
            mpv.set_option_string_list("http-header-fields", &headers)?;
        }
        mpv.initialize()?;

        for &(id, name, format) in OBSERVED {
            mpv.observe(id, name, format)?;
        }

        let snapshot = Arc::new(Mutex::new(PlayerSnapshot {
            session,
            sub_visible: true,
            speed: 1.0,
            motion: request.video.motion,
            enhancement: request.video.enhancement,
            picture: request.video.picture,
            ..Default::default()
        }));
        let visuals = Arc::new(Mutex::new(visual_state(&mpv, request.video.enhancement, request.video.picture)));
        let stop = Arc::new(AtomicBool::new(false));
        let events = {
            let (mpv, stop, snapshot, visuals) = (mpv.clone(), stop.clone(), snapshot.clone(), visuals.clone());
            std::thread::Builder::new()
                .name("nuvio-mpv-events".into())
                .spawn(move || event_loop(mpv, stop, snapshot, sink, visuals))
                .map_err(|e| PlayerError::Mpv(format!("event thread: {e}")))?
        };

        let player = Self {
            mpv: Some(mpv),
            stop,
            events: Some(events),
            snapshot,
            visuals,
            applied_style: Mutex::new(None),
            resize_mode: Mutex::new(ResizeMode::Fit),
        };
        player.apply_subtitle_style(&SubtitleStyle::default())?;
        Ok(player)
    }

    /// Raw `mpv_handle*` for `MpvGlContext::new`.
    pub fn raw_mpv_handle(&self) -> *mut std::ffi::c_void {
        self.mpv().raw_handle()
    }

    fn mpv(&self) -> &Mpv {
        self.mpv.as_deref().expect("player used after shutdown")
    }

    pub fn load(&self, request: &LoadRequest) -> Result<(), PlayerError> {
        let mpv = self.mpv();
        mpv.set_property("pause", if request.paused { "yes" } else { "no" })?;
        let options = load_options(request);
        let source = playback_source(&request.url, request.audio_url.as_deref());
        if options.is_empty() {
            mpv.command(&["loadfile", &source])
        } else {
            mpv.command(&["loadfile", &source, "replace", "-1", &options])
        }
    }

    pub fn snapshot(&self) -> PlayerSnapshot {
        self.snapshot.lock().expect("snapshot lock").clone()
    }

    pub fn property(&self, name: &str) -> Option<String> {
        self.mpv().get_string(name)
    }

    pub fn execute(&self, command: &PlayerCommand) -> Result<(), PlayerError> {
        let mpv = self.mpv();
        match command {
            PlayerCommand::SetPaused { paused } => mpv.set_property("pause", if *paused { "yes" } else { "no" }),
            PlayerCommand::TogglePause => mpv.command(&["cycle", "pause"]),
            PlayerCommand::Seek { seconds, relative } => mpv.command(&[
                "seek",
                &format!("{seconds:.3}"),
                if *relative { "relative+exact" } else { "absolute+exact" },
            ]),
            PlayerCommand::SetVolume { volume } => mpv.set_property_f64("volume", volume.clamp(0.0, VOLUME_MAX)),
            PlayerCommand::SetMute { mute } => mpv.set_property("mute", if *mute { "yes" } else { "no" }),
            PlayerCommand::SetSpeed { speed } => mpv.set_property_f64("speed", speed.clamp(SPEED_MIN, SPEED_MAX)),
            PlayerCommand::SetAudioTrack { id } => mpv.set_property("aid", id),
            PlayerCommand::SetVideoTrack { id } => mpv.set_property("vid", id),
            PlayerCommand::SetAudioLanguages { languages } => {
                mpv.set_property("alang", &languages.join(","))?;
                mpv.set_property("aid", "auto")
            }
            PlayerCommand::SetSubtitleTrack { id } => mpv.set_property("sid", id),
            PlayerCommand::AddSubtitle { url, title, lang } => {
                if url.is_empty() {
                    Ok(())
                } else {
                    mpv.command(&[
                        "sub-add",
                        url,
                        "select",
                        title.as_deref().unwrap_or(""),
                        lang.as_deref().unwrap_or(""),
                    ])
                }
            }
            PlayerCommand::RemoveExternalSubtitles { select_id } => {
                let count = mpv.get_i64("track-list/count").unwrap_or(0);
                for index in (0..count).rev() {
                    let p = format!("track-list/{index}");
                    let external = mpv.get_string(&format!("{p}/type")).as_deref() == Some("sub")
                        && mpv.get_flag(&format!("{p}/external")).unwrap_or(false);
                    if external {
                        if let Some(id) = mpv.get_i64(&format!("{p}/id")).filter(|id| *id >= 0) {
                            mpv.command(&["sub-remove", &id.to_string()])?;
                        }
                    }
                }
                match select_id {
                    Some(id) if *id >= 0 => mpv.set_property("sid", &id.to_string()),
                    _ => mpv.set_property("sid", "no"),
                }
            }
            PlayerCommand::SetSubtitleVisible { visible } => {
                mpv.set_property("sub-visibility", if *visible { "yes" } else { "no" })
            }
            PlayerCommand::SetSubtitleDelay { ms } => mpv.set_property_f64(
                "sub-delay",
                (*ms).clamp(-SUBTITLE_DELAY_LIMIT_MS, SUBTITLE_DELAY_LIMIT_MS) as f64 / 1000.0,
            ),
            PlayerCommand::SetSubtitleSpeed { speed } => mpv.set_property_f64("sub-speed", speed.clamp(0.9, 1.1)),
            PlayerCommand::SetSecondarySubtitle { id } => match id {
                Some(id) => {
                    mpv.set_property("secondary-sub-visibility", "no")?;
                    mpv.set_property_f64("secondary-sub-delay", 0.0)?;
                    mpv.set_property("secondary-sid", id)
                }
                None => mpv.set_property("secondary-sid", "no"),
            },
            PlayerCommand::SetAudioDelay { ms } => mpv.set_property_f64(
                "audio-delay",
                (*ms).clamp(-AUDIO_DELAY_LIMIT_MS, AUDIO_DELAY_LIMIT_MS) as f64 / 1000.0,
            ),
            PlayerCommand::SetAudioAmplification { db } => {
                let gain = 100.0 * 10f64.powf((*db).clamp(0, 10) as f64 / 20.0);
                mpv.set_property_f64("volume", gain.min(1000.0))
            }
            PlayerCommand::SetAudioDownmix { layout } => {
                mpv.set_property("audio-channels", if layout.is_empty() { "auto" } else { layout })
            }
            PlayerCommand::SetBuffer {
                max_seconds,
                back_seconds,
                max_bytes,
                back_bytes,
            } => {
                if *max_seconds > 0.0 {
                    mpv.set_property_f64("cache-secs", *max_seconds)?;
                }
                if *back_seconds > 0.0 {
                    mpv.set_property_f64("demuxer-readahead-secs", *back_seconds)?;
                }
                if *max_bytes > 0 {
                    mpv.set_property("demuxer-max-bytes", &max_bytes.to_string())?;
                }
                if *back_bytes > 0 {
                    mpv.set_property("demuxer-max-back-bytes", &back_bytes.to_string())?;
                }
                Ok(())
            }
            PlayerCommand::FrameStep { back } => {
                mpv.command(&[if *back { "frame-back-step" } else { "frame-step" }])
            }
            PlayerCommand::ApplySubtitleStyle { style } => self.apply_subtitle_style(style),
            PlayerCommand::SetMotion { motion } => {
                for (name, value) in motion.properties() {
                    mpv.set_property(name, value)?;
                }
                if let Ok(mut snapshot) = self.snapshot.lock() {
                    snapshot.motion = *motion;
                }
                Ok(())
            }
            PlayerCommand::SetEnhancement { enhancement } => {
                let mut state = self.visuals.lock().expect("visuals lock");
                state.enhancement = *enhancement;
                apply_visuals(mpv, &mut state)?;
                if let Ok(mut snapshot) = self.snapshot.lock() {
                    snapshot.enhancement = *enhancement;
                }
                Ok(())
            }
            PlayerCommand::SetPicture { picture } => {
                let mut state = self.visuals.lock().expect("visuals lock");
                state.picture = picture.sanitized();
                apply_visuals(mpv, &mut state)?;
                if let Ok(mut snapshot) = self.snapshot.lock() {
                    snapshot.picture = state.picture;
                }
                Ok(())
            }
            PlayerCommand::SetCompare { active } => {
                let mut state = self.visuals.lock().expect("visuals lock");
                state.compare = *active;
                apply_visuals(mpv, &mut state)
            }
            PlayerCommand::SetResizeMode { mode } => {
                *self.resize_mode.lock().expect("mode lock") = *mode;
                self.apply_resize_mode(*mode)
            }
        }
    }

    fn apply_resize_mode(&self, mode: ResizeMode) -> Result<(), PlayerError> {
        let mpv = self.mpv();
        let (keepaspect, panscan) = match mode {
            ResizeMode::Fit => ("yes", "0.0"),
            ResizeMode::Fill | ResizeMode::Zoom => ("yes", "1.0"),
            ResizeMode::Stretch => ("no", "0.0"),
        };
        mpv.set_property("keepaspect", keepaspect)?;
        mpv.set_property("panscan", panscan)?;
        mpv.set_property("video-unscaled", "no")
    }

    pub fn apply_subtitle_style(&self, style: &SubtitleStyle) -> Result<(), PlayerError> {
        crate::common::apply_subtitle_style_to(self.mpv(), &self.applied_style, style)
    }

    pub fn shutdown(&mut self) {
        if self.mpv.is_none() {
            return;
        }
        self.stop.store(true, Ordering::SeqCst);
        if let Some(mpv) = &self.mpv {
            mpv.wakeup();
        }
        if let Some(events) = self.events.take() {
            let _ = events.join();
        }
        self.mpv.take();
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shutdown();
    }
}
