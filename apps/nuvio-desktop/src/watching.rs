//! What the player knows about the movie or episode that is playing, and its commands: subtitles
//! to choose from, the skip buttons and the next-episode moment.

use crate::AppState;
use crate::services::{self, segments, subtitles};
use nuvio_core::autosync::{compute_alignment_v2, parse_cues};
use nuvio_core::autosync_map::{
    AutoSyncCollector, AutoSyncKind, MIN_LINES, Span, fit_subtitles, pick_reference_track, spans_of,
};
use nuvio_core::skip::{self, Chapter, Moments, Segment, Threshold};
use nuvio_core::stream::StreamItem;
use nuvio_core::sync_memory::{ActiveSyncMap, CheckAhead, SyncMap, SyncTick, sync_key};
use nuvio_player::{PlayerCommand, PlayerSnapshot};
use nuvio_store::library::PlaybackItem;
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, State};

pub struct Playing {
    session: u64,
    parent_id: String,
    movie: bool,
    video: subtitles::Video,
    /// Video URL + headers of this playback, used to read embedded subtitle tracks for auto-sync.
    video_url: String,
    video_headers: std::collections::BTreeMap<String, String>,
    target: Option<segments::Target>,
    /// The last list shown (an option's index points into it).
    found: Mutex<Vec<subtitles::Found>>,
    /// Complete answers of this session: addons and services are asked once.
    listed: tokio::sync::Mutex<Option<subtitles::SubtitleList>>,
    segments: tokio::sync::OnceCell<Vec<Vec<Segment>>>,
    /// Subtitle loaded from `found` (auto sync needs its original cues); `None` for file tracks.
    selected: Mutex<Option<usize>>,
    /// One sync at a time per playback.
    syncing: tokio::sync::Mutex<()>,
    /// Cancel flag of a sync by ear under way.
    ear: Mutex<Option<Arc<AtomicBool>>>,
    /// A multi-part sync map being followed as the film plays (its delay is kept at
    /// `map.delay_at(position)`); `None` for a plain constant timing.
    active_sync: Mutex<Option<ActiveSyncMap>>,
    /// A timing found by listening, checked ahead as the film plays.
    check_ahead: Mutex<Option<CheckState>>,
    /// Whisper engine loaded for a model file, with the file it was loaded from.
    whisper_engine: Mutex<Option<(std::path::PathBuf, Arc<nuvio_app::whisper::WhisperEngine>)>>,
    /// The subtitle was picked by the user (not auto-selected): never switch it for another file.
    user_chose_subtitle: AtomicBool,
    /// Following the video's own embedded subtitles as they play (hidden secondary track).
    live_follow: Mutex<Option<LiveFollow>>,
    /// The viewer's timing before an automatic sync replaced it (delay, speed, memory key),
    /// for Undo.
    before_sync: Mutex<Option<(i64, f64, Option<String>)>>,
}

/// Listening to the video's own subtitle track as it plays (mpv's hidden second track),
/// collecting its lines for [`AutoSyncCollector`] until a clear fit appears.
struct LiveFollow {
    collector: AutoSyncCollector,
    sid: String,
    last_text: String,
    last_text_start: f64,
    lines_at_last_look: usize,
    base_delay_ms: i64,
    key: Option<String>,
    disabled: bool,
    running: bool,
    pending: Option<SyncMap>,
    stop_requested: bool,
}

/// Checking a followed, listened-for map ahead: the schedule/doubt, the file's cues, and a
/// result a worker thread computed (applied on the next snapshot tick).
struct CheckState {
    ahead: CheckAhead,
    cues: Vec<nuvio_core::autosync::SyncCue>,
    by: String,
    running: bool,
    pending: Option<CheckOutcome>,
    cancel: Arc<AtomicBool>,
}

enum CheckOutcome {
    Agree(f64),
    Unclear,
    Mismatch(f64, f64, f64),
    /// The film stalled to load while listening: gave way, no more automatic checks here.
    GaveWay,
}

/// Outcome of a subtitle auto-sync run, shown in the subtitle menu.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoSyncStatus {
    pub status: &'static str,
    pub offset_ms: Option<i64>,
    /// Subtitle speed applied (1 = same frame rate).
    pub speed: Option<f64>,
    pub references: usize,
    /// Extra detail for the menu message (e.g. the other file that fits).
    pub detail: Option<String>,
}

impl AutoSyncStatus {
    fn of(status: &'static str) -> Self {
        Self {
            status,
            offset_ms: None,
            speed: None,
            references: 0,
            detail: None,
        }
    }
}

/// Applies `film = file x speed + delay`. A delay past the player's limit falls back to
/// `fallback_ms` (the equivalent shift in the middle of the file) at normal speed.
fn apply_timing(
    state: &AppState,
    playing: &Playing,
    delay_ms: i64,
    speed: f64,
    fallback_ms: i64,
) -> Result<(i64, f64), String> {
    #[cfg(windows)]
    let limit = nuvio_player::player::SUBTITLE_DELAY_LIMIT_MS;
    #[cfg(not(windows))]
    let limit = nuvio_player::SUBTITLE_DELAY_LIMIT_MS;
    let other_rate = speed.is_finite() && (speed - 1.0).abs() > 1e-6;
    let (delay_ms, speed) = if !other_rate {
        (delay_ms, 1.0)
    } else if delay_ms.abs() <= limit {
        (delay_ms, speed)
    } else {
        (fallback_ms, 1.0)
    };
    let delay_ms = delay_ms.clamp(-limit, limit);
    state.with_player(|p| {
        if p.snapshot().session != playing.session {
            return Err("this playback has ended".into());
        }
        p.execute(&PlayerCommand::SetSubtitleSpeed { speed })
            .map_err(|e| e.to_string())?;
        p.execute(&PlayerCommand::SetSubtitleDelay { ms: delay_ms })
            .map_err(|e| e.to_string())
    })?;
    Ok((delay_ms, speed))
}

impl Playing {
    pub fn new(session: u64, item: &PlaybackItem, stream: &StreamItem, url: &str) -> Self {
        let (season, episode) = (
            item.season_number.map(i64::from),
            item.episode_number.map(i64::from),
        );
        let movie = item.content_type.eq_ignore_ascii_case("movie")
            || (season.is_none() && episode.is_none() && item.video_id == item.parent_meta_id);
        let hints = &stream.behavior_hints;
        Self {
            session,
            parent_id: item.parent_meta_id.clone(),
            movie,
            video: subtitles::Video {
                content_type: item.content_type.clone(),
                id: item.video_id.clone(),
                hash: hints.video_hash.clone(),
                size: hints.video_size,
                filename: hints
                    .filename
                    .clone()
                    .or_else(|| subtitles::filename_from_url(url)),
                own: stream.subtitles.clone(),
            },
            video_url: url.to_string(),
            video_headers: stream.playback_request_headers().into_iter().collect(),
            target: segments::target(&item.parent_meta_id, &item.video_id, season, episode, movie),
            found: Mutex::default(),
            listed: tokio::sync::Mutex::new(None),
            segments: tokio::sync::OnceCell::new(),
            selected: Mutex::new(None),
            syncing: tokio::sync::Mutex::new(()),
            ear: Mutex::new(None),
            active_sync: Mutex::new(None),
            check_ahead: Mutex::new(None),
            whisper_engine: Mutex::new(None),
            user_chose_subtitle: AtomicBool::new(false),
            live_follow: Mutex::new(None),
            before_sync: Mutex::new(None),
        }
    }
}

/// The subtitle language picked by hand, kept for the next episodes of that title while the app
/// runs (`None`: turned off).
#[derive(Debug, Clone)]
pub struct Choice {
    parent_id: String,
    language: Option<String>,
}

fn playing(state: &AppState, session: u64) -> Result<Arc<Playing>, String> {
    let current = state.playing.lock().expect("playing lock").clone();
    current
        .filter(|p| p.session == session)
        .ok_or_else(|| "this playback has ended".to_string())
}

/// Subtitle languages to select at start: the one picked for this title, else the settings'.
pub fn subtitle_languages(
    state: &AppState,
    parent_id: Option<&str>,
    preferred: Vec<String>,
) -> Vec<String> {
    let choice = state
        .subtitle_choice
        .lock()
        .expect("subtitle choice")
        .clone();
    match choice.filter(|c| Some(c.parent_id.as_str()) == parent_id) {
        Some(choice) => choice.language.into_iter().collect(),
        None => preferred,
    }
}

fn remember(state: &AppState, language: Option<String>) {
    let parent = state
        .playing
        .lock()
        .expect("playing lock")
        .as_ref()
        .map(|p| p.parent_id.clone());
    if let Some(parent_id) = parent {
        *state.subtitle_choice.lock().expect("subtitle choice") = Some(Choice {
            parent_id,
            language,
        });
    }
}

/// `SetSubtitleTrack` sent by the UI.
pub fn track_chosen(state: &AppState, id: &str) {
    // A track from the video itself has no downloadable original for auto sync.
    if let Some(current) = state.playing.lock().expect("playing lock").clone() {
        *current.selected.lock().expect("subtitle selected") = None;
        *current.active_sync.lock().expect("active sync lock") = None;
        *current.check_ahead.lock().expect("check-ahead lock") = None;
        *current.before_sync.lock().expect("before-sync lock") = None;
        stop_live_follow(state, &current);
    }
    if id == "no" {
        return remember(state, None);
    }
    let Ok(snapshot) = state.with_player(|p| Ok(p.snapshot())) else {
        return;
    };
    if let Some(track) = snapshot
        .tracks
        .iter()
        .find(|t| t.kind == "sub" && t.id.to_string() == id)
    {
        if let Some(language) = track.lang.clone() {
            remember(state, Some(language));
        }
    }
}

/// Public title id and episode used by the IntroDB submission button in the player.
pub fn submit_target(state: &AppState, session: u64) -> Result<(String, i64, i64), String> {
    let playing = playing(state, session)?;
    match playing.target.as_ref() {
        Some(segments::Target::Imdb {
            id,
            episode: Some((season, episode)),
        }) => Ok((id.clone(), *season, *episode)),
        _ => Err("Este vídeo não tem uma série IMDb com temporada e episódio.".into()),
    }
}

fn credential(state: &AppState, provider: &str) -> String {
    state
        .app_store
        .provider_credentials()
        .ok()
        .and_then(|all| {
            all.get(&state.active_profile())
                .and_then(|p| p.get(provider))
                .cloned()
        })
        .unwrap_or_default()
}

async fn list(state: &AppState, playing: &Playing) -> Result<subtitles::SubtitleList, String> {
    let mut listed = playing.listed.lock().await;
    if let Some(known) = listed.as_ref() {
        return Ok(known.clone());
    }
    let loaded = state.addons.loaded().await?;
    let (found, list) =
        subtitles::search(&state.addons.client, &loaded.manifests, &playing.video).await;
    *playing.found.lock().expect("subtitles found") = found;
    // An addon that failed is asked again when the menu opens again.
    if list.failed == 0 {
        *listed = Some(list.clone());
    }
    Ok(list)
}

async fn load(state: &AppState, playing: &Playing, index: usize) -> Result<Option<String>, String> {
    let chosen = playing
        .found
        .lock()
        .expect("subtitles found")
        .get(index)
        .cloned()
        .ok_or("unknown subtitle")?;
    let file = subtitles::download(
        &state.addons.client,
        &chosen.url,
        &format!("{}-{index}", playing.session),
    )
    .await?;
    let language =
        services::playback::normalize_language(&chosen.language).filter(|l| l != "unknown");
    let command = PlayerCommand::AddSubtitle {
        url: file.to_string_lossy().into_owned(),
        title: Some(chosen.title),
        lang: language.clone(),
    };
    state.with_player(|p| {
        if p.snapshot().session != playing.session {
            return Err("this playback has ended".into());
        }
        p.execute(&command).map_err(|e| e.to_string())?;
        p.execute(&PlayerCommand::SetSubtitleVisible { visible: true })
            .map_err(|e| e.to_string())
    })?;
    *playing.selected.lock().expect("subtitle selected") = Some(index);
    *playing.active_sync.lock().expect("active sync lock") = None;
    *playing.check_ahead.lock().expect("check-ahead lock") = None;
    *playing.before_sync.lock().expect("before-sync lock") = None;
    stop_live_follow(state, &playing);
    Ok(language)
}

/// What a timing found for this playback and subtitle file is remembered by: the title and
/// episode, the release (the stream's filename), the stream's length and the file itself
/// (`nuvio_core::sync_memory::sync_key`). `None` until the length is known.
fn sync_memory_key(playing: &Playing, duration: f64, subtitle_url: &str) -> Option<String> {
    sync_key(
        if playing.movie { "movie" } else { "tv" },
        &playing.parent_id,
        &playing.video.id,
        playing.video.filename.as_deref().unwrap_or_default(),
        duration,
        subtitle_url,
    )
}

/// Puts a sync map on the playing file and returns the `(delay_ms, speed)` now in effect.
/// A single-part map is a constant speed + delay (falling back to the shift at the middle of
/// the file at normal speed when the delay passes the player's limit, as `apply_timing`); a
/// multi-part map is followed dynamically: subtitle speed 1 and a delay kept at
/// `map.delay_at(now)` by [`observe_snapshot`] as the film plays.
fn activate_map(
    state: &AppState,
    playing: &Playing,
    map: &SyncMap,
    middle_ms: i64,
    now: f64,
    sid: Option<String>,
    key: Option<String>,
    follow: bool,
) -> Option<(i64, f64)> {
    if !follow {
        if let Some((speed, shift)) = map.as_single() {
            *playing.active_sync.lock().expect("active sync lock") = None;
            let delay_ms = (shift * 1000.0).round() as i64;
            let fallback_ms = delay_ms + ((speed - 1.0) * middle_ms as f64).round() as i64;
            return apply_timing(state, playing, delay_ms, speed, fallback_ms).ok();
        }
    }
    let delay_ms = ((map.delay_at(now) * 1000.0).round() as i64).clamp(-60_000, 60_000);
    state
        .with_player(|p| {
            if p.snapshot().session != playing.session {
                return Err("this playback has ended".into());
            }
            p.execute(&PlayerCommand::SetSubtitleSpeed { speed: 1.0 })
                .map_err(|e| e.to_string())?;
            p.execute(&PlayerCommand::SetSubtitleDelay { ms: delay_ms })
                .map_err(|e| e.to_string())
        })
        .ok()?;
    *playing.active_sync.lock().expect("active sync lock") =
        Some(ActiveSyncMap::new(map.clone(), sid, key, delay_ms));
    Some((
        delay_ms,
        map.parts().first().map(|part| part.speed).unwrap_or(1.0),
    ))
}

/// Starts checking a timing found by listening ahead as the film plays. A reference timing
/// ("the video's own subtitles") is never checked: it came timed for this very file.
fn begin_check_ahead(
    playing: &Playing,
    cues: Vec<nuvio_core::autosync::SyncCue>,
    by: &str,
    places: usize,
    agreed_up_to: f64,
) {
    let mut check = playing.check_ahead.lock().expect("check-ahead lock");
    *check = (by != "the video's own subtitles").then(|| CheckState {
        ahead: CheckAhead::new(places, agreed_up_to),
        cues,
        by: by.to_string(),
        running: false,
        pending: None,
        cancel: Arc::new(AtomicBool::new(false)),
    });
}

/// The embedded text track to listen to: a full one (not only forced lines), plain before
/// styled, in the file's language first, then English.
fn pick_secondary_sid(snapshot: &PlayerSnapshot, want_lang: Option<&str>) -> Option<String> {
    const TEXT_CODECS: [&str; 9] = [
        "subrip",
        "srt",
        "ass",
        "ssa",
        "webvtt",
        "mov_text",
        "text",
        "microdvd",
        "subviewer",
    ];
    fn primary2(lang: &str) -> String {
        lang.chars()
            .filter(|c| c.is_ascii_alphabetic())
            .take(2)
            .collect::<String>()
            .to_ascii_lowercase()
    }
    let want = want_lang.map(primary2);
    let mut best: Option<(u8, i64, String)> = None;
    for track in snapshot
        .tracks
        .iter()
        .filter(|track| track.kind == "sub" && !track.external && !track.forced)
    {
        let text_codec = match &track.codec {
            None => true,
            Some(codec) => TEXT_CODECS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(codec)),
        };
        if !text_codec {
            continue;
        }
        let lang = track.lang.as_deref().map(primary2).unwrap_or_default();
        let rank = if want.as_deref() == Some(lang.as_str()) && !lang.is_empty() {
            0
        } else if lang == "en" {
            1
        } else {
            2
        };
        let candidate = (rank, track.id, track.id.to_string());
        if best.as_ref().is_none_or(|current| {
            candidate.0 < current.0 || (candidate.0 == current.0 && candidate.1 < current.1)
        }) {
            best = Some(candidate);
        }
    }
    best.map(|(_, _, id)| id)
}

/// Takes the hidden secondary track off and forgets the listening state.
fn stop_live_follow(state: &AppState, playing: &Playing) {
    if playing
        .live_follow
        .lock()
        .expect("live follow lock")
        .take()
        .is_some()
    {
        let _ = state.with_player(|p| {
            p.execute(&PlayerCommand::SetSecondarySubtitle { id: None })
                .map_err(|e| e.to_string())
        });
    }
}

/// Starts following the video's own subtitles as they play (their lines are collected from
/// the hidden secondary track by [`live_follow_tick`]). Never over a timing of the viewer's
/// own, unless asked by hand (`manual`).
fn start_live_follow(
    state: &AppState,
    playing: &Playing,
    snapshot: &PlayerSnapshot,
    target: &[nuvio_core::autosync::SyncCue],
    language: Option<&str>,
    key: Option<&str>,
    manual: bool,
) -> bool {
    if !manual
        && snapshot.sub_delay_ms != 0
        && playing
            .active_sync
            .lock()
            .expect("active sync lock")
            .is_none()
    {
        return false;
    }
    let Some(sid) = pick_secondary_sid(snapshot, language) else {
        return false;
    };
    *playing.live_follow.lock().expect("live follow lock") = Some(LiveFollow {
        collector: AutoSyncCollector::new(spans_of(target)),
        sid: sid.clone(),
        last_text: String::new(),
        last_text_start: snapshot.time_pos,
        lines_at_last_look: 0,
        base_delay_ms: snapshot.sub_delay_ms,
        key: key.map(str::to_string),
        disabled: false,
        running: false,
        pending: None,
        stop_requested: false,
    });
    state
        .with_player(|p| {
            p.execute(&PlayerCommand::SetSecondarySubtitle { id: Some(sid) })
                .map_err(|e| e.to_string())
        })
        .is_ok()
}

/// One tick of live following: apply a fitted verdict, collect the secondary track's lines
/// as they show, and look again every few lines (on a worker thread).
fn live_follow_tick(
    state: &AppState,
    playing: &Arc<Playing>,
    snapshot: &PlayerSnapshot,
    emitter: &AppHandle,
) {
    // Apply a verdict a worker computed, unless the viewer touched the delay meanwhile.
    let pending = {
        let mut guard = playing.live_follow.lock().expect("live follow lock");
        match guard.as_mut() {
            None => None,
            Some(live) => {
                if live.disabled {
                    live.pending = None;
                    None
                } else if snapshot.sub_delay_ms != live.base_delay_ms
                    && playing
                        .active_sync
                        .lock()
                        .expect("active sync lock")
                        .is_none()
                {
                    // The viewer's own timing comes first.
                    live.disabled = true;
                    live.pending = None;
                    None
                } else {
                    live.pending.take()
                }
            }
        }
    };
    if let Some(map) = pending {
        let key = playing
            .live_follow
            .lock()
            .expect("live follow lock")
            .as_ref()
            .and_then(|live| live.key.clone());
        remember_before_sync(playing, snapshot, &key);
        if let Some((ms, speed)) = activate_map(
            state,
            playing,
            &map,
            0,
            snapshot.time_pos,
            snapshot.sid.clone(),
            key.clone(),
            false,
        ) {
            if let Some(k) = &key {
                let _ = state.app_store.remember_subtitle_sync(
                    k.clone(),
                    map.clone(),
                    "the video's own subtitles",
                );
            }
            eprintln!("[autosync] following the video's own subtitles: {map}");
            let _ = emitter.emit(
                "subtitle-sync-applied",
                SyncAppliedEvent {
                    session: snapshot.session,
                    offset_ms: ms,
                    speed,
                    status: "applied",
                },
            );
        }
    }
    // Gave up (nothing clear after a couple of hundred lines): take the hidden track off.
    let stop_now = {
        let mut guard = playing.live_follow.lock().expect("live follow lock");
        if guard.as_ref().is_some_and(|live| live.stop_requested) {
            *guard = None;
            true
        } else {
            false
        }
    };
    if stop_now {
        let _ = state.with_player(|p| {
            p.execute(&PlayerCommand::SetSecondarySubtitle { id: None })
                .map_err(|e| e.to_string())
        });
        eprintln!(
            "[autosync] following the video's own subtitles: no clear match, stopped listening"
        );
        return;
    }
    // Collect lines as the secondary text changes; look every eight lines once there are enough.
    let spawn = {
        let mut guard = playing.live_follow.lock().expect("live follow lock");
        let Some(live) = guard.as_mut() else { return };
        live.collector.position(snapshot.time_pos.max(0.0));
        let mut spawn = None;
        if snapshot.secondary_sub_text != live.last_text {
            if !live.last_text.is_empty() {
                // The line ended when the new text appeared (stamped by the event loop).
                let ended = if snapshot.secondary_sub_since > 0.0 {
                    snapshot.secondary_sub_since
                } else {
                    snapshot.time_pos
                };
                live.collector.line(live.last_text_start, ended);
                if !live.running
                    && live.pending.is_none()
                    && live.collector.line_count() >= MIN_LINES
                    && live.collector.line_count() - live.lines_at_last_look >= 8
                {
                    live.running = true;
                    live.lines_at_last_look = live.collector.line_count();
                    spawn = Some((
                        live.collector.heard(),
                        live.collector.file_spans(),
                        live.collector.played(),
                    ));
                }
            }
            live.last_text = snapshot.secondary_sub_text.clone();
            live.last_text_start = if snapshot.secondary_sub_since > 0.0 {
                snapshot.secondary_sub_since
            } else {
                snapshot.time_pos
            };
        }
        spawn
    };
    if let Some((heard, file, played)) = spawn {
        let playing_worker = playing.clone();
        std::thread::spawn(move || {
            let verdict = fit_subtitles(&heard, &file, &played, false);
            let give_up =
                heard.len() >= AutoSyncCollector::MAX_LINES && verdict.kind != AutoSyncKind::Fits;
            if let Ok(mut guard) = playing_worker.live_follow.lock() {
                if let Some(live) = guard.as_mut() {
                    live.running = false;
                    if verdict.kind == AutoSyncKind::Fits {
                        live.pending = verdict.map;
                    } else if give_up {
                        live.stop_requested = true;
                    }
                }
            }
        });
    }
}

/// One player-state tick for a multi-part sync map being followed (see [`activate_map`]):
/// keeps the subtitle delay at the map's for this position. Called from the snapshot sink in
/// `main.rs`, so it must never call `Player::snapshot()` — the sink runs on the player's
/// event thread under its snapshot lock; `execute` itself takes no snapshot lock.
pub fn observe_snapshot(state: &AppState, snapshot: &PlayerSnapshot, emitter: &AppHandle) {
    let Some(playing) = state.playing.lock().expect("playing lock").clone() else {
        return;
    };
    if playing.session != snapshot.session {
        return;
    }
    apply_pending_check(state, &playing, snapshot);
    live_follow_tick(state, &playing, snapshot, emitter);
    let (tick, key) = {
        let mut guard = playing.active_sync.lock().expect("active sync lock");
        match guard.as_mut() {
            None => (SyncTick::Keep, None),
            Some(active) => {
                let tick = active.tick(
                    snapshot.time_pos,
                    snapshot.sub_delay_ms,
                    snapshot.sub_speed,
                    snapshot.sid.as_deref(),
                );
                let key = active.key().map(str::to_owned);
                if matches!(tick, SyncTick::ManualOverride | SyncTick::TrackChanged) {
                    *guard = None;
                }
                (tick, key)
            }
        }
    };
    match tick {
        SyncTick::Apply(ms) => {
            let _ = state.with_player(|p| {
                p.execute(&PlayerCommand::SetSubtitleDelay { ms })
                    .map_err(|e| e.to_string())
            });
        }
        // The viewer's own timing comes first — and a timing they overrode is not recalled again.
        SyncTick::ManualOverride => {
            *playing.check_ahead.lock().expect("check-ahead lock") = None;
            if let Some(live) = playing
                .live_follow
                .lock()
                .expect("live follow lock")
                .as_mut()
            {
                live.disabled = true;
            }
            if let Some(key) = key {
                let _ = state.app_store.forget_subtitle_sync(&key);
            }
        }
        SyncTick::TrackChanged => {
            *playing.check_ahead.lock().expect("check-ahead lock") = None;
        }
        SyncTick::Keep => {}
    }
    maybe_spawn_check(state, &playing, snapshot);
}

/// Applies a check-ahead result a worker thread computed (see [`maybe_spawn_check`]).
fn apply_pending_check(state: &AppState, playing: &Playing, snapshot: &PlayerSnapshot) {
    let outcome = {
        let mut guard = playing.check_ahead.lock().expect("check-ahead lock");
        guard.as_mut().and_then(|check| check.pending.take())
    };
    let Some(outcome) = outcome else { return };
    let now = std::time::Instant::now();
    match outcome {
        CheckOutcome::Agree(end) => {
            if let Some(check) = playing
                .check_ahead
                .lock()
                .expect("check-ahead lock")
                .as_mut()
            {
                check.ahead.on_agree(end, now);
            }
        }
        CheckOutcome::Unclear => {
            if let Some(check) = playing
                .check_ahead
                .lock()
                .expect("check-ahead lock")
                .as_mut()
            {
                check.ahead.on_unclear(now);
            }
        }
        CheckOutcome::GaveWay => {
            // The film stopped to load while listening: no more automatic checks for this
            // file until asked again (Sync now / sync by audio starts them afresh).
            *playing.check_ahead.lock().expect("check-ahead lock") = None;
            eprintln!("[autosync] checked ahead: gave way while the film loaded");
        }
        CheckOutcome::Mismatch(local, heard_start, heard_end) => {
            let (map, old_key) = {
                let guard = playing.active_sync.lock().expect("active sync lock");
                match guard.as_ref() {
                    Some(active) => (Some(active.map().clone()), active.key().map(str::to_owned)),
                    None => (None, None),
                }
            };
            let Some(map) = map else { return };
            let new_map = {
                let mut guard = playing.check_ahead.lock().expect("check-ahead lock");
                guard.as_mut().and_then(|check| {
                    check
                        .ahead
                        .on_mismatch(local, heard_start, heard_end, &map, now)
                })
            };
            let Some(new_map) = new_map else { return };
            let by = {
                let guard = playing.check_ahead.lock().expect("check-ahead lock");
                guard
                    .as_ref()
                    .map(|check| check.by.clone())
                    .unwrap_or_default()
            };
            let delay_ms = ((new_map.delay_at(snapshot.time_pos) * 1000.0).round() as i64)
                .clamp(-60_000, 60_000);
            let _ = state.with_player(|p| {
                p.execute(&PlayerCommand::SetSubtitleSpeed { speed: 1.0 })
                    .map_err(|e| e.to_string())?;
                p.execute(&PlayerCommand::SetSubtitleDelay { ms: delay_ms })
                    .map_err(|e| e.to_string())
            });
            *playing.active_sync.lock().expect("active sync lock") = Some(ActiveSyncMap::new(
                new_map.clone(),
                snapshot.sid.clone(),
                old_key.clone(),
                delay_ms,
            ));
            if let Some(key) = &old_key {
                let _ = state
                    .app_store
                    .remember_subtitle_sync(key.clone(), new_map.clone(), &by);
            }
            eprintln!("[autosync] checked ahead: a new part, map is now {new_map}");
        }
    }
}

/// Starts hearing a stretch ahead when one is due (see `CheckAhead`): a worker thread
/// decodes it and checks it against the followed map; the result lands here on a later tick.
/// A torrent/P2P playback (its sound comes from peers: listening would take from the
/// film's own download, so by-ear listening and check-aheads stay off for it).
fn is_torrent_playback(state: &AppState, session: u64) -> bool {
    state.p2p_session.load(Ordering::Relaxed) == session
}

/// Remembers the viewer's timing before an automatic sync replaces it, for Undo (only the
/// first replacement in a session: that is the timing the viewer had).
fn remember_before_sync(playing: &Playing, snapshot: &PlayerSnapshot, key: &Option<String>) {
    let mut slot = playing.before_sync.lock().expect("before-sync lock");
    if slot.is_none() {
        *slot = Some((snapshot.sub_delay_ms, snapshot.sub_speed, key.clone()));
    }
}

fn maybe_spawn_check(state: &AppState, playing: &Arc<Playing>, snapshot: &PlayerSnapshot) {
    if is_torrent_playback(state, snapshot.session) {
        return;
    }
    if snapshot.buffering {
        // The film stopped to load: a check under way gives way at once.
        if let Some(check) = playing
            .check_ahead
            .lock()
            .expect("check-ahead lock")
            .as_ref()
        {
            check.cancel.store(true, Ordering::Relaxed);
        }
        return;
    }
    if snapshot.paused || !snapshot.loaded || snapshot.duration <= 0.0 {
        return;
    }
    let now = std::time::Instant::now();
    let spawn = {
        let mut guard = playing.check_ahead.lock().expect("check-ahead lock");
        let Some(check) = guard.as_mut() else { return };
        if check.running || !check.ahead.due(now) {
            return;
        }
        let map = {
            let active = playing.active_sync.lock().expect("active sync lock");
            active.as_ref().map(|active| active.map().clone())
        };
        let Some(map) = map else { return };
        match check_at(&map, &check.cues, snapshot.time_pos, snapshot.duration) {
            Some(at) => {
                check.running = true;
                check.cancel.store(false, Ordering::Relaxed);
                Some((check.cues.clone(), map, at, check.cancel.clone()))
            }
            None => {
                check.ahead.reschedule(now, 5);
                None
            }
        }
    };
    let Some((cues, map, at, cancel)) = spawn else {
        return;
    };
    let model_path = whisper_model_path(state);
    let url = playing.video_url.clone();
    let headers: Vec<(String, String)> = playing
        .video_headers
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let playing_clone = playing.clone();
    std::thread::spawn(move || {
        run_check_worker(
            playing_clone,
            url,
            headers,
            cues,
            map,
            at,
            model_path,
            cancel,
        )
    });
}

/// The first stretch from 20 s ahead holding at least six of the file's lines (by the map).
fn check_at(
    map: &SyncMap,
    cues: &[nuvio_core::autosync::SyncCue],
    now: f64,
    duration: f64,
) -> Option<f64> {
    let mut t = now + 20.0;
    while t + 30.0 <= duration && t < now + 600.0 {
        let inside = cues
            .iter()
            .filter(|cue| {
                let (speed, shift) = map.part_at(t);
                let f = cue.start_ms as f64 / 1000.0 * speed + shift;
                f >= t && f <= t + 30.0
            })
            .count();
        if inside >= 6 {
            return Some(t);
        }
        t += 10.0;
    }
    None
}

/// The downloaded Whisper model for this device, when sync by the words is on.
fn whisper_model_path(state: &AppState) -> Option<std::path::PathBuf> {
    if !state.app_store.subtitle_sync_ai().unwrap_or(false) {
        return None;
    }
    let model = nuvio_app::whisper::WhisperModel::for_device();
    nuvio_app::whisper::find_model(
        &nuvio_app::whisper::model_dir(&state.app_store.dir()),
        model,
    )
}

/// The engine for a model file, loaded once per file and cached on the playback.
fn engine_for_path(
    playing: &Playing,
    path: &std::path::Path,
) -> Option<Arc<nuvio_app::whisper::WhisperEngine>> {
    {
        let cache = playing.whisper_engine.lock().expect("whisper engine lock");
        if let Some((cached_path, engine)) = cache.as_ref() {
            if cached_path.as_path() == path {
                return Some(engine.clone());
            }
        }
    }
    let engine = nuvio_app::whisper::WhisperEngine::open(
        path,
        nuvio_app::whisper::WhisperModel::for_device(),
    )
    .map(Arc::new)?;
    *playing.whisper_engine.lock().expect("whisper engine lock") =
        Some((path.to_path_buf(), engine.clone()));
    Some(engine)
}

fn run_check_worker(
    playing: Arc<Playing>,
    url: String,
    headers: Vec<(String, String)>,
    cues: Vec<nuvio_core::autosync::SyncCue>,
    map: SyncMap,
    at: f64,
    model_path: Option<std::path::PathBuf>,
    cancel: Arc<AtomicBool>,
) {
    let engine = model_path
        .as_ref()
        .and_then(|path| engine_for_path(&playing, path));
    let stopped = cancel.clone();
    let outcome = match crate::audio_sync::hear_stretch_words(
        &url,
        &headers,
        at,
        30.0,
        &move || stopped.load(Ordering::Relaxed),
        engine.as_deref(),
    ) {
        None => {
            if cancel.load(Ordering::Relaxed) {
                CheckOutcome::GaveWay
            } else {
                CheckOutcome::Unclear
            }
        }
        Some((heard, words)) => {
            let local = words
                .as_ref()
                .and_then(|words| nuvio_core::word_sync::check_words(words, &cues, &map))
                .or_else(|| {
                    nuvio_core::autosync_audio::check_speech(
                        &heard,
                        &nuvio_core::autosync_audio::spoken_lines(&cues),
                        &map,
                    )
                });
            match local {
                Some(shift) if (shift - map.part_at(at).1).abs() <= 0.35 => {
                    CheckOutcome::Agree(heard.end())
                }
                Some(shift) => CheckOutcome::Mismatch(shift, at, heard.end()),
                None => CheckOutcome::Unclear,
            }
        }
    };
    if let Some(check) = playing
        .check_ahead
        .lock()
        .expect("check-ahead lock")
        .as_mut()
    {
        check.running = false;
        check.pending = Some(outcome);
    }
}

/// Reads a downloaded subtitle into cues for the sync engine (UTF-8, BOM tolerant for now).
async fn cues_of(
    client: &nuvio_core::client::AddonClient,
    url: &str,
    name: &str,
) -> Result<Vec<nuvio_core::autosync::SyncCue>, String> {
    let file = subtitles::download(client, url, name).await?;
    let bytes = std::fs::read(&file).map_err(|e| e.to_string())?;
    Ok(parse_cues(&String::from_utf8_lossy(&bytes), url))
}

/// Port of the original's `AutomaticDelaySyncEngine`: compares the loaded subtitle with the other
/// timelines of this title and applies one validated constant delay. No confident match means no
/// change — the original rejects ambiguous or drifting timelines instead of guessing.
async fn auto_sync(state: &AppState, session: u64, manual: bool) -> Result<AutoSyncStatus, String> {
    let profile = state
        .app_store
        .profile_settings(state.active_profile())
        .map_err(|e| e.to_string())?;
    if !profile.player.subtitle.auto_sync_enabled && !manual {
        return Ok(AutoSyncStatus::of("disabled"));
    }
    let playing = playing(state, session)?;
    let Ok(_guard) = playing.syncing.try_lock() else {
        return Ok(AutoSyncStatus::of("busy"));
    };
    let snapshot = state.with_player(|p| Ok(p.snapshot()))?;
    if snapshot.session != session {
        return Err("this playback has ended".into());
    }
    // The viewer's own timing comes first: an automatic run never replaces a delay they set
    // (Sync now, by hand, still does).
    if !manual
        && snapshot.sub_delay_ms != 0
        && playing
            .active_sync
            .lock()
            .expect("active sync lock")
            .is_none()
    {
        return Ok(AutoSyncStatus {
            status: "manual-timing",
            offset_ms: Some(snapshot.sub_delay_ms),
            speed: Some(snapshot.sub_speed),
            references: 0,
            detail: None,
        });
    }
    let Some(index) = *playing.selected.lock().expect("subtitle selected") else {
        return Ok(AutoSyncStatus::of("not-applicable"));
    };
    let found: Vec<subtitles::Found> = playing.found.lock().expect("subtitles found").clone();
    let Some(chosen) = found.get(index) else {
        return Ok(AutoSyncStatus::of("not-applicable"));
    };
    let language = services::playback::normalize_language(&chosen.language);
    let target = cues_of(
        &state.addons.client,
        &chosen.url,
        &format!("{session}-autosync-target-{index}"),
    )
    .await?;
    if target.len() < 4 {
        return Ok(AutoSyncStatus::of("not-applicable"));
    }
    // Timed before, for this video and file: in time at once. Asked for by hand ("Sync now"
    // in the menu sends manual=true): forgotten first and heard afresh.
    let key = sync_memory_key(&playing, snapshot.duration, &chosen.url);
    if manual {
        if let Some(key) = &key {
            let _ = state.app_store.forget_subtitle_sync(key);
        }
    } else if let Some(key) = &key {
        if let Ok(Some(entry)) = state.app_store.recalled_subtitle_sync(key) {
            let middle_ms = (target.first().map(|c| c.start_ms).unwrap_or(0)
                + target.last().map(|c| c.start_ms).unwrap_or(0))
                / 2;
            let follow = entry.by != "the video's own subtitles";
            remember_before_sync(&playing, &snapshot, &Some(key.clone()));
            if let Some((ms, speed)) = activate_map(
                state,
                &playing,
                &entry.map,
                middle_ms,
                snapshot.time_pos,
                snapshot.sid.clone(),
                Some(key.clone()),
                follow,
            ) {
                eprintln!(
                    "[autosync] remembered for this video and file: {} ({})",
                    entry.map, entry.by
                );
                if follow {
                    begin_check_ahead(&playing, target.clone(), &entry.by, 1, snapshot.time_pos);
                }
                return Ok(AutoSyncStatus {
                    status: "applied",
                    offset_ms: Some(ms),
                    speed: Some(speed),
                    references: 0,
                    detail: None,
                });
            }
        }
    }
    // Embedded subtitle tracks of the video itself are the strongest references (no extra download
    // of a subtitle file); the original reads them from the MP4/MKV index via HTTP ranges.
    let mut embedded_tracks: Vec<nuvio_core::embedded_subs::EmbeddedTrack> = Vec::new();
    if playing.video_url.starts_with("http://") || playing.video_url.starts_with("https://") {
        if let Ok(tracks) = nuvio_core::embedded_subs::load_embedded_tracks(
            &playing.video_url,
            &playing.video_headers,
        )
        .await
        {
            embedded_tracks = tracks
                .into_iter()
                .filter(|track| track.cues.len() >= 4)
                .collect();
        }
    }
    // Whole-film fit against the best embedded track: a piecewise map (a scene cut, a reel
    // change) is followed dynamically as the film plays. No clear fit there falls through to
    // the activity/DP alignment over every reference below.
    if let Some(reference) = pick_reference_track(&embedded_tracks, language.as_deref()) {
        let video = spans_of(&reference.cues);
        let file = spans_of(&target);
        let known_end = video
            .last()
            .map(|l| l.1)
            .unwrap_or(0.0)
            .max(snapshot.duration)
            + 1.0;
        let verdict = fit_subtitles(&video, &file, &[(0.0, known_end)], true);
        eprintln!(
            "[autosync] vs embedded {} ({:?}): {:?} {}",
            reference.id, reference.language, verdict.kind, verdict.why
        );
        if verdict.kind == AutoSyncKind::Fits {
            if let Some(map) = &verdict.map {
                let middle_ms = (target.first().map(|c| c.start_ms).unwrap_or(0)
                    + target.last().map(|c| c.start_ms).unwrap_or(0))
                    / 2;
                remember_before_sync(&playing, &snapshot, &key);
                if let Some((ms, speed)) = activate_map(
                    state,
                    &playing,
                    map,
                    middle_ms,
                    snapshot.time_pos,
                    snapshot.sid.clone(),
                    key.clone(),
                    false,
                ) {
                    if let Some(k) = &key {
                        let _ = state.app_store.remember_subtitle_sync(
                            k.clone(),
                            map.clone(),
                            "the video's own subtitles",
                        );
                    }
                    return Ok(AutoSyncStatus {
                        status: "applied",
                        offset_ms: Some(ms),
                        speed: Some(speed),
                        references: 1,
                        detail: None,
                    });
                }
            }
        }
    }
    let mut references: Vec<Vec<nuvio_core::autosync::SyncCue>> = embedded_tracks
        .into_iter()
        .map(|track| track.cues)
        .collect();
    for (other, option) in found.iter().enumerate() {
        if references.len() >= 3 {
            break;
        }
        if other == index {
            continue;
        }
        if language.is_some()
            && services::playback::normalize_language(&option.language) != language
        {
            continue;
        }
        if let Ok(cues) = cues_of(
            &state.addons.client,
            &option.url,
            &format!("{session}-autosync-ref-{other}"),
        )
        .await
        {
            if cues.len() >= 4 {
                references.push(cues);
            }
        }
        if references.len() >= 3 {
            break;
        }
    }
    let alignment = if references.is_empty() {
        None
    } else {
        compute_alignment_v2(&target, &references)
    };
    match alignment {
        Some(alignment) => {
            // A file made for another frame rate gets its speed too, not just one delay that drifts.
            remember_before_sync(&playing, &snapshot, &key);
            let (ms, speed) = apply_timing(
                state,
                &playing,
                alignment.intercept_ms,
                alignment.scale,
                alignment.offset_ms,
            )?;
            if let Some(key) = &key {
                let _ = state.app_store.remember_subtitle_sync(
                    key.clone(),
                    SyncMap::single(alignment.scale, alignment.intercept_ms as f64 / 1000.0),
                    "the video's own subtitles",
                );
            }
            Ok(AutoSyncStatus {
                status: "applied",
                offset_ms: Some(ms),
                speed: Some(speed),
                references: references.len(),
                detail: None,
            })
        }
        None => {
            // Nothing to compare files with (or nothing clear): follow the video's own
            // subtitles as they play, with the hidden secondary track, until one fits.
            if start_live_follow(
                state,
                &playing,
                &snapshot,
                &target,
                language.as_deref(),
                key.as_deref(),
                manual,
            ) {
                eprintln!("[autosync] following the video's own subtitles as it plays");
                return Ok(AutoSyncStatus {
                    status: "listening",
                    offset_ms: None,
                    speed: None,
                    references: 0,
                    detail: None,
                });
            }
            if references.is_empty() {
                // Nothing embedded (or another addon file): the menu's "sync by audio" button listens to
                // the film itself; this one never does, so it cannot replace a subtitle by surprise.
                Ok(AutoSyncStatus::of("no-reference"))
            } else {
                Ok(AutoSyncStatus::of("no-match"))
            }
        }
    }
}

/// Nothing embedded in a wanted language: the first addon subtitle that has one, unless the user
/// chose something meanwhile (`AddonSubtitleStartupMode`).
pub async fn select_from_addons(app: AppHandle, session: u64, wanted: Vec<String>) {
    let state = app.state::<AppState>();
    let still_off = || {
        state
            .with_player(|p| Ok(p.snapshot()))
            .is_ok_and(|s| s.session == session && s.sid.as_deref().is_none_or(|sid| sid == "no"))
    };
    let choice = |state: &AppState| {
        state
            .subtitle_choice
            .lock()
            .expect("subtitle choice")
            .as_ref()
            .map(|c| c.language.clone())
    };
    let before = choice(&state);
    if !still_off() {
        return;
    }
    let Ok(playing) = playing(&state, session) else {
        return;
    };
    let Ok(list) = list(&state, &playing).await else {
        return;
    };
    let matched = wanted.iter().find_map(|language| {
        list.options
            .iter()
            .find(|o| services::playback::language_matches(Some(&o.language), language))
    });
    if let Some(option) = matched {
        if still_off() && choice(&state) == before {
            if load(&state, &playing, option.index).await.is_ok() {
                // Same as the original: a preferred add-on subtitle is synced as soon as it loads.
                let _ = auto_sync(&state, session, false).await;
            }
        }
    }
}

#[tauri::command]
pub async fn player_subtitles(
    state: State<'_, AppState>,
    session: u64,
) -> Result<subtitles::SubtitleList, String> {
    state.ensure_unlocked()?;
    match playing(&state, session) {
        Ok(playing) => list(&state, &playing).await,
        // Live TV and trailers: only the tracks of the file.
        Err(_) => Ok(Default::default()),
    }
}

#[tauri::command]
pub async fn player_subtitle_load(
    state: State<'_, AppState>,
    session: u64,
    index: usize,
) -> Result<(), String> {
    state.ensure_unlocked()?;
    let playing = playing(&state, session)?;
    playing.user_chose_subtitle.store(true, Ordering::Relaxed);
    let language = load(&state, &playing, index).await?;
    if language.is_some() {
        remember(&state, language);
    }
    // Automatic sync also for a subtitle picked by hand (when the profile asks for it).
    let enabled = state
        .app_store
        .profile_settings(state.active_profile())
        .map(|settings| settings.player.subtitle.auto_sync_enabled)
        .unwrap_or(false);
    if enabled {
        let _ = auto_sync(&state, session, false).await;
    }
    Ok(())
}

/// Syncs the loaded add-on subtitle against the other timelines of this title.
#[tauri::command]
pub async fn player_subtitle_autosync(
    state: State<'_, AppState>,
    session: u64,
) -> Result<AutoSyncStatus, String> {
    state.ensure_unlocked()?;
    auto_sync(&state, session, true).await
}

enum EarRunOutcome {
    Words(crate::audio_sync::EarWordsFound),
    Ear(crate::audio_sync::Outcome),
}

/// A sync the live following found while the film plays, for the menu's message.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SyncAppliedEvent {
    session: u64,
    offset_ms: i64,
    speed: f64,
    status: &'static str,
}

/// Progress of a sync by ear (0..1), for the bar of the subtitle menu.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct EarProgress {
    session: u64,
    progress: f64,
}

/// "Sincronizar pelo áudio" of the subtitle menu: listens to the film's own sound, only when the
/// user clicks it. `subtitle-sync-progress` events feed the menu's bar; it can be cancelled.
#[tauri::command]
pub async fn player_subtitle_sync_audio(
    app: AppHandle,
    state: State<'_, AppState>,
    session: u64,
) -> Result<AutoSyncStatus, String> {
    state.ensure_unlocked()?;
    let playing = playing(&state, session)?;
    let Ok(_guard) = playing.syncing.try_lock() else {
        return Ok(AutoSyncStatus::of("busy"));
    };
    let snapshot = state.with_player(|p| Ok(p.snapshot()))?;
    if snapshot.session != session {
        return Err("this playback has ended".into());
    }
    let Some(index) = *playing.selected.lock().expect("subtitle selected") else {
        return Ok(AutoSyncStatus::of("no-subtitle"));
    };
    let found = playing.found.lock().expect("subtitles found").clone();
    let Some(chosen) = found.get(index) else {
        return Ok(AutoSyncStatus::of("no-subtitle"));
    };
    let target = cues_of(
        &state.addons.client,
        &chosen.url,
        &format!("{session}-ear-target-{index}"),
    )
    .await?;
    if target.len() < 4 {
        return Ok(AutoSyncStatus::of("no-subtitle"));
    }
    // Not over a torrent: its sound comes from peers, and listening would take from the
    // film's own download (a remembered timing above still applies on load).
    if is_torrent_playback(&state, session) {
        return Ok(AutoSyncStatus {
            status: "no-match",
            offset_ms: None,
            speed: None,
            references: 0,
            detail: Some("torrent: listening would slow the download".into()),
        });
    }
    // Asked for by hand: a remembered timing for this file is forgotten and heard afresh.
    let key = sync_memory_key(&playing, snapshot.duration, &chosen.url);
    if let Some(key) = &key {
        let _ = state.app_store.forget_subtitle_sync(key);
    }
    let cancel = {
        let mut ear = playing.ear.lock().expect("ear");
        if ear.is_some() {
            return Ok(AutoSyncStatus::of("busy"));
        }
        let cancel = Arc::new(AtomicBool::new(false));
        *ear = Some(cancel.clone());
        cancel
    };
    // With Whisper on and its model here, the words are tried first (then a bridge file in
    // the film's language for one in another, then speech); the other same-language files
    // are fetched now so a fitting one can be named — or switched to — afterwards.
    let target_lang = services::playback::normalize_language(&chosen.language);
    let model_path = whisper_model_path(&state);
    let (bridges, others): (
        Vec<(String, Vec<nuvio_core::autosync::SyncCue>)>,
        Vec<(String, Vec<nuvio_core::autosync::SyncCue>)>,
    ) = if model_path.is_some() {
        let mut bridges: Vec<(String, Vec<nuvio_core::autosync::SyncCue>)> = Vec::new();
        let mut per_lang: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        for (other, option) in found.iter().enumerate() {
            let Some(lang) = services::playback::normalize_language(&option.language) else {
                continue;
            };
            if target_lang.as_deref() == Some(lang.as_str())
                || per_lang.get(&lang).copied().unwrap_or(0) >= 2
            {
                continue;
            }
            if let Ok(cues) = cues_of(
                &state.addons.client,
                &option.url,
                &format!("{session}-ear-bridge-{other}"),
            )
            .await
            {
                if cues.len() >= 50 {
                    *per_lang.entry(lang.clone()).or_insert(0) += 1;
                    bridges.push((lang, cues));
                }
            }
        }
        let mut others: Vec<(String, Vec<nuvio_core::autosync::SyncCue>)> = Vec::new();
        for (other, option) in found.iter().enumerate() {
            if other == index || others.len() >= 5 {
                continue;
            }
            if target_lang.is_some()
                && services::playback::normalize_language(&option.language) != target_lang
            {
                continue;
            }
            if let Ok(cues) = cues_of(
                &state.addons.client,
                &option.url,
                &format!("{session}-ear-other-{other}"),
            )
            .await
            {
                if cues.len() >= 50 {
                    others.push((option.url.clone(), cues));
                }
            }
        }
        (bridges, others)
    } else {
        (Vec::new(), Vec::new())
    };
    let headers: Vec<(String, String)> = playing
        .video_headers
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let url = playing.video_url.clone();
    let flag = cancel.clone();
    let emitter = app.clone();
    let (duration, now) = (snapshot.duration, snapshot.time_pos);
    let playing_for_engine = playing.clone();
    let target_for_check = target.clone();
    let outcome = tokio::task::spawn_blocking(move || {
        let last = Mutex::new(None::<std::time::Instant>);
        let progress = move |value: f64| {
            let mut last = last.lock().expect("ear progress");
            if value < 1.0
                && last.is_some_and(|at: std::time::Instant| {
                    at.elapsed() < std::time::Duration::from_millis(150)
                })
            {
                return;
            }
            *last = Some(std::time::Instant::now());
            let _ = emitter.emit(
                "subtitle-sync-progress",
                EarProgress {
                    session,
                    progress: value,
                },
            );
        };
        let engine = model_path
            .as_ref()
            .and_then(|path| engine_for_path(&playing_for_engine, path));
        if engine.is_some() {
            match crate::audio_sync::sync_words_by_ear(
                &url,
                &headers,
                &target,
                target_lang.as_deref(),
                duration,
                now,
                engine.as_deref(),
                &bridges,
                &others,
                &flag,
                &progress,
            ) {
                crate::audio_sync::EarWordsOutcome::Found(found) => {
                    return EarRunOutcome::Words(found);
                }
                crate::audio_sync::EarWordsOutcome::Cancelled => {
                    return EarRunOutcome::Ear(crate::audio_sync::Outcome::Cancelled);
                }
                crate::audio_sync::EarWordsOutcome::NoMatch
                | crate::audio_sync::EarWordsOutcome::Unavailable(_) => {}
            }
        }
        EarRunOutcome::Ear(crate::audio_sync::sync_by_ear(
            &url, &headers, &target, duration, now, &flag, &progress,
        ))
    })
    .await;
    *playing.ear.lock().expect("ear") = None;
    let outcome = outcome.map_err(|e| e.to_string())?;
    if cancel.load(Ordering::Relaxed) {
        return Ok(AutoSyncStatus::of("cancelled"));
    }
    match outcome {
        EarRunOutcome::Words(words_found) => {
            let middle_ms = (target_for_check.first().map(|c| c.start_ms).unwrap_or(0)
                + target_for_check.last().map(|c| c.start_ms).unwrap_or(0))
                / 2;
            if let Some(other_url) = &words_found.other_url {
                let other_key = sync_memory_key(&playing, duration, other_url);
                if let Some(k) = &other_key {
                    let _ = state.app_store.remember_subtitle_sync(
                        k.clone(),
                        words_found.map.clone(),
                        &words_found.by,
                    );
                }
                if playing.user_chose_subtitle.load(Ordering::Relaxed) {
                    // The file in use was picked by hand: name the one that fits, keep this one.
                    let name = found
                        .iter()
                        .find(|option| &option.url == other_url)
                        .map(|option| {
                            if option.title.is_empty() {
                                option.url.clone()
                            } else {
                                option.title.clone()
                            }
                        })
                        .unwrap_or_else(|| other_url.clone());
                    let delay_ms = ((words_found.map.delay_at(now) * 1000.0).round() as i64)
                        .clamp(-60_000, 60_000);
                    let speed = words_found.map.parts().first().map(|part| part.speed);
                    return Ok(AutoSyncStatus {
                        status: "other-file-fits",
                        offset_ms: Some(delay_ms),
                        speed,
                        references: 0,
                        detail: Some(name),
                    });
                }
                // Picked for the user: switch to the file that fits, then put its timing on it.
                if let Some((other_index, _)) = found
                    .iter()
                    .enumerate()
                    .find(|(_, option)| &option.url == other_url)
                {
                    let _ = load(&state, &playing, other_index).await;
                }
                remember_before_sync(&playing, &snapshot, &other_key);
                let activated = activate_map(
                    &state,
                    &playing,
                    &words_found.map,
                    middle_ms,
                    snapshot.time_pos,
                    snapshot.sid.clone(),
                    other_key.clone(),
                    true,
                );
                let Some((ms, speed)) = activated else {
                    return Err("this playback has ended".into());
                };
                if let Some((other_index, option)) = found
                    .iter()
                    .enumerate()
                    .find(|(_, option)| &option.url == other_url)
                {
                    if let Ok(other_cues) = cues_of(
                        &state.addons.client,
                        &option.url,
                        &format!("{session}-ear-other-{other_index}"),
                    )
                    .await
                    {
                        begin_check_ahead(
                            &playing,
                            other_cues,
                            &words_found.by,
                            words_found.places,
                            snapshot.time_pos,
                        );
                    }
                }
                Ok(AutoSyncStatus {
                    status: "applied-by-ear",
                    offset_ms: Some(ms),
                    speed: Some(speed),
                    references: 0,
                    detail: None,
                })
            } else {
                remember_before_sync(&playing, &snapshot, &key);
                let activated = activate_map(
                    &state,
                    &playing,
                    &words_found.map,
                    middle_ms,
                    snapshot.time_pos,
                    snapshot.sid.clone(),
                    key.clone(),
                    true,
                );
                let Some((ms, speed)) = activated else {
                    return Err("this playback has ended".into());
                };
                if let Some(k) = &key {
                    let _ = state.app_store.remember_subtitle_sync(
                        k.clone(),
                        words_found.map.clone(),
                        &words_found.by,
                    );
                }
                begin_check_ahead(
                    &playing,
                    target_for_check.clone(),
                    &words_found.by,
                    words_found.places,
                    snapshot.time_pos,
                );
                Ok(AutoSyncStatus {
                    status: "applied-by-ear",
                    offset_ms: Some(ms),
                    speed: Some(speed),
                    references: 0,
                    detail: None,
                })
            }
        }
        EarRunOutcome::Ear(crate::audio_sync::Outcome::Found(found)) => {
            let map = SyncMap::single(found.scale, found.shift);
            remember_before_sync(&playing, &snapshot, &key);
            let activated = activate_map(
                &state,
                &playing,
                &map,
                0,
                snapshot.time_pos,
                snapshot.sid.clone(),
                key.clone(),
                true,
            );
            let Some((ms, speed)) = activated else {
                return Err("this playback has ended".into());
            };
            if let Some(key) = &key {
                let _ = state.app_store.remember_subtitle_sync(
                    key.clone(),
                    map.clone(),
                    "the dialogue",
                );
            }
            begin_check_ahead(
                &playing,
                target_for_check.clone(),
                "the dialogue",
                found.agree.max(1),
                snapshot.time_pos,
            );
            Ok(AutoSyncStatus {
                status: "applied-by-ear",
                offset_ms: Some(ms),
                speed: Some(speed),
                references: 0,
                detail: None,
            })
        }
        EarRunOutcome::Ear(crate::audio_sync::Outcome::NoMatch) => {
            Ok(AutoSyncStatus::of("no-match"))
        }
        EarRunOutcome::Ear(crate::audio_sync::Outcome::Cancelled) => {
            Ok(AutoSyncStatus::of("cancelled"))
        }
        EarRunOutcome::Ear(crate::audio_sync::Outcome::Unavailable(message)) => {
            Ok(AutoSyncStatus {
                status: "unavailable",
                offset_ms: None,
                speed: None,
                references: 0,
                detail: Some(message),
            })
        }
    }
}

/// Stops the sync by ear under way.
#[tauri::command]
pub fn player_subtitle_sync_cancel(state: State<'_, AppState>, session: u64) {
    if let Ok(playing) = playing(&state, session) {
        if let Some(cancel) = playing.ear.lock().expect("ear").as_ref() {
            cancel.store(true, Ordering::Relaxed);
        }
        let engine = playing
            .whisper_engine
            .lock()
            .expect("whisper engine lock")
            .as_ref()
            .map(|(_, engine)| engine.clone());
        if let Some(engine) = engine {
            engine.abort();
        }
    }
}

/// Undo (the subtitle menu): takes the timing the automatic sync set off, back to what the
/// file had before it, and forgets the remembered timing so it is not recalled again.
#[tauri::command]
pub fn player_subtitle_sync_undo(
    state: State<'_, AppState>,
    session: u64,
) -> Result<AutoSyncStatus, String> {
    let playing = playing(&state, session)?;
    let (delay_ms, speed, key) = playing
        .before_sync
        .lock()
        .expect("before-sync lock")
        .take()
        .unwrap_or((0, 1.0, None));
    stop_live_follow(&state, &playing);
    *playing.active_sync.lock().expect("active sync lock") = None;
    *playing.check_ahead.lock().expect("check-ahead lock") = None;
    state.with_player(|p| {
        if p.snapshot().session != session {
            return Err("this playback has ended".into());
        }
        p.execute(&PlayerCommand::SetSubtitleSpeed { speed })
            .map_err(|e| e.to_string())?;
        p.execute(&PlayerCommand::SetSubtitleDelay { ms: delay_ms })
            .map_err(|e| e.to_string())
    })?;
    if let Some(key) = &key {
        let _ = state.app_store.forget_subtitle_sync(key);
    }
    Ok(AutoSyncStatus {
        status: "undone",
        offset_ms: Some(delay_ms),
        speed: Some(speed),
        references: 0,
        detail: None,
    })
}

/// Sync by the words spoken (Whisper): availability, the device-local switch and its model.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WhisperStatus {
    /// The native bridge library is loadable in this build.
    pub offered: bool,
    pub enabled: bool,
    pub model: String,
    pub model_bytes: u64,
    pub downloaded: bool,
}

#[derive(Clone, Serialize)]
struct WhisperProgress {
    progress: f64,
}

fn whisper_status_inner(state: &AppState) -> Result<WhisperStatus, String> {
    let model = nuvio_app::whisper::WhisperModel::for_device();
    Ok(WhisperStatus {
        offered: nuvio_app::whisper::whisper_offered(),
        enabled: state
            .app_store
            .subtitle_sync_ai()
            .map_err(|e| e.to_string())?,
        model: model.name.to_string(),
        model_bytes: model.bytes,
        downloaded: nuvio_app::whisper::find_model(
            &nuvio_app::whisper::model_dir(&state.app_store.dir()),
            model,
        )
        .is_some(),
    })
}

#[tauri::command]
pub fn whisper_status(state: State<'_, AppState>) -> Result<WhisperStatus, String> {
    whisper_status_inner(&state)
}

/// Downloads the speech model (checked against its SHA-256) and turns sync by the words on.
#[tauri::command]
pub async fn whisper_download(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<WhisperStatus, String> {
    state.ensure_unlocked()?;
    let model = nuvio_app::whisper::WhisperModel::for_device();
    let dir = nuvio_app::whisper::model_dir(&state.app_store.dir());
    state.whisper_cancel.store(false, Ordering::Relaxed);
    let cancel = state.whisper_cancel.clone();
    let emitter = app.clone();
    let result = tokio::task::spawn_blocking(move || {
        let last = Mutex::new(None::<std::time::Instant>);
        nuvio_app::whisper::download_model(&dir, model, &cancel, &move |progress| {
            let mut last = last.lock().expect("whisper progress");
            if progress < 1.0
                && last.is_some_and(|at: std::time::Instant| {
                    at.elapsed() < std::time::Duration::from_millis(150)
                })
            {
                return;
            }
            *last = Some(std::time::Instant::now());
            let _ = emitter.emit("whisper-progress", WhisperProgress { progress });
        })
    })
    .await
    .map_err(|e| e.to_string())?;
    result.map_err(|error| error)?;
    state
        .app_store
        .set_subtitle_sync_ai(true)
        .map_err(|e| e.to_string())?;
    whisper_status_inner(&state)
}

#[tauri::command]
pub fn whisper_cancel(state: State<'_, AppState>) {
    state.whisper_cancel.store(true, Ordering::Relaxed);
}

#[tauri::command]
pub fn whisper_set_enabled(
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<WhisperStatus, String> {
    state
        .app_store
        .set_subtitle_sync_ai(enabled)
        .map_err(|e| e.to_string())?;
    if !enabled {
        state.whisper_cancel.store(true, Ordering::Relaxed);
        if let Some(playing) = state.playing.lock().expect("playing lock").clone() {
            let _ = playing
                .whisper_engine
                .lock()
                .expect("whisper engine lock")
                .take();
        }
    }
    whisper_status_inner(&state)
}

#[tauri::command]
pub fn whisper_delete(state: State<'_, AppState>) -> Result<WhisperStatus, String> {
    let model = nuvio_app::whisper::WhisperModel::for_device();
    nuvio_app::whisper::delete_model(
        &nuvio_app::whisper::model_dir(&state.app_store.dir()),
        model,
    )?;
    state
        .app_store
        .set_subtitle_sync_ai(false)
        .map_err(|e| e.to_string())?;
    if let Some(playing) = state.playing.lock().expect("playing lock").clone() {
        let _ = playing
            .whisper_engine
            .lock()
            .expect("whisper engine lock")
            .take();
    }
    whisper_status_inner(&state)
}

/// Applies the profile's subtitle style to what is playing (the quick adjustments of the menu).
#[tauri::command]
pub async fn player_subtitle_style(state: State<'_, AppState>) -> Result<(), String> {
    let settings = state
        .app_store
        .profile_settings(state.active_profile())
        .map_err(|e| e.to_string())?
        .player;
    let font = services::fonts::mpv_font(&state.app_store, &settings.subtitle.font_id);
    let style = services::playback::subtitle_style(&settings, font);
    state.with_player(|p| {
        p.execute(&PlayerCommand::ApplySubtitleStyle { style })
            .map_err(|e| e.to_string())
    })
}

#[tauri::command]
pub async fn player_moments(state: State<'_, AppState>, session: u64) -> Result<Moments, String> {
    let Ok(playing) = playing(&state, session) else {
        return Ok(Moments::default());
    };
    let settings = state
        .app_store
        .profile_settings(state.active_profile())
        .map_err(|e| e.to_string())?
        .player;
    let snapshot = state.with_player(|p| Ok(p.snapshot()))?;
    if snapshot.session != session {
        return Ok(Moments::default());
    }
    let mut found = Vec::new();
    if settings.skip_segments_enabled {
        let services = match &playing.target {
            Some(target) => {
                let config = segments::SkipConfig {
                    anime_skip_enabled: settings.skip_segments_enabled
                        && settings.anime_skip_enabled,
                    anime_skip_client_id: credential(&state, "animeskip"),
                };
                playing
                    .segments
                    .get_or_init(|| segments::fetch(&state.addons.client, target, &config))
                    .await
                    .clone()
            }
            None => Vec::new(),
        };
        let chapters: Vec<Chapter> = snapshot
            .chapters
            .iter()
            .map(|c| Chapter {
                time: c.time,
                title: c.title.clone(),
            })
            .collect();
        found = skip::merge(
            skip::from_chapters(&chapters, snapshot.duration, playing.movie),
            services,
            playing.movie,
        );
    }
    let threshold = if settings.next_episode_threshold_mode == "MINUTES_BEFORE_END" {
        Threshold::MinutesBeforeEnd(settings.next_episode_threshold_minutes)
    } else {
        Threshold::Percent(settings.next_episode_threshold_percent)
    };
    Ok(skip::plan(
        &found,
        snapshot.duration,
        threshold,
        &settings.auto_skip_segments,
    ))
}
