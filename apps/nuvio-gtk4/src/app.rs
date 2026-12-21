use crate::gtk_ui::i18n::t;
use crate::gtk_ui::player::FullPlayerWidget;
use crate::gtk_ui::player_menus::{SubtitleChoice, SubtitleTarget};
use crate::gtk_ui::screens::details::DetailsScreen;
use crate::gtk_ui::screens::entity::EntityScreen;
use crate::gtk_ui::screens::folder::FolderScreen;
use crate::gtk_ui::screens::home::HomeScreen;
use crate::gtk_ui::screens::library::LibraryScreen;
use crate::gtk_ui::screens::livetv::LiveTvScreen;
use crate::gtk_ui::screens::profiles::ProfilesScreen;
use crate::gtk_ui::screens::search::SearchScreen;
use crate::gtk_ui::screens::see_all::SeeAllScreen;
use crate::gtk_ui::screens::servers_browse::ServersBrowseScreen;
use crate::gtk_ui::screens::services_settings::tracking_value;
use crate::gtk_ui::screens::settings::SettingsScreen;
use crate::gtk_ui::screens::streams::StreamsDialog;
use crate::gtk_ui::screens::welcome::WelcomeScreen;
use crate::gtk_ui::sidebar::{NavRoute, Sidebar, apply_color, initial};
use crate::gtk_ui::trailer_popup::TrailerPopup;
use crate::gtk_ui::util::run_blocking;
use crate::gtk_ui::xtream::Section;
use crate::player_service::PlayerSession;
use gtk4::prelude::*;
use gtk4::{
    Application, ApplicationWindow, Box as GtkBox, Button, DropDown, Entry, Label, Orientation,
    Stack, StackTransitionType, TextDirection,
};
use nuvio_app::audio_sync::{Outcome, sync_by_ear};
use nuvio_app::services::livetv::Channel;
use nuvio_app::streams::StreamEntry;
use nuvio_app::{AppCore, playback};
use nuvio_core::autosync::SyncCue;
use nuvio_core::catalog::MetaPreview;
use nuvio_core::meta::MetaTrailer;
use nuvio_player::{LoadRequest, PlayerCommand, PlayerSnapshot, SnapshotSink, VideoConfig};
use nuvio_store::library::{PlaybackItem, ProgressEntry};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

/// The subtitle the "sync by ear" button listens against.
#[derive(Clone)]
struct EarTarget {
    cues: Vec<SyncCue>,
    /// Where the file came from (its URL or local path): what a found timing is remembered
    /// by (`nuvio_core::sync_memory::sync_key`).
    url: Option<String>,
    /// The file's normalized language code, when the loader knows it (reference ranking).
    language: Option<String>,
}

enum EarMessage {
    Progress(f64),
    Done(Outcome),
    WordsDone(nuvio_app::audio_sync::EarWordsOutcome),
}

/// Checking a followed, listened-for map ahead (worker computes, sink tick applies).
struct CheckState {
    ahead: nuvio_core::sync_memory::CheckAhead,
    cues: Vec<SyncCue>,
    by: String,
    running: bool,
    pending: Option<CheckOutcome>,
    cancel: Arc<AtomicBool>,
}

#[derive(Debug)]
enum CheckOutcome {
    Agree(f64),
    Unclear,
    Mismatch(f64, f64, f64),
    GaveWay,
}

/// Downloads a subtitle file and parses its cues (on a worker thread).
fn download_cues(core: &AppCore, url: &str, name: &str) -> Result<Vec<SyncCue>, String> {
    let file = core
        .runtime
        .block_on(nuvio_app::services::subtitles::download(
            &core.addons.client,
            url,
            name,
        ))?;
    let bytes = std::fs::read(&file).map_err(|error| error.to_string())?;
    Ok(nuvio_core::autosync::parse_cues(
        &String::from_utf8_lossy(&bytes),
        url,
    ))
}

/// The Whisper engine for a model file, loaded once per file (shared by the ear worker and
/// the check-ahead worker).
fn whisper_engine_for(
    cache: &Arc<Mutex<Option<(PathBuf, Arc<nuvio_app::whisper::WhisperEngine>)>>>,
    path: &std::path::Path,
) -> Option<Arc<nuvio_app::whisper::WhisperEngine>> {
    {
        let cached = cache.lock().ok()?;
        if let Some((cached_path, engine)) = cached.as_ref() {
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
    if let Ok(mut slot) = cache.lock() {
        *slot = Some((path.to_path_buf(), engine.clone()));
    }
    Some(engine)
}

/// Per-tick Watch Party player state (the original runtime's locals in
/// `PlayerScreenRuntimeParty`): last reported presence, sequence identity, seek/correction
/// timing, nudge, behind mode and local-change detection.
#[derive(Default)]
struct PartyTickState {
    last_status: Option<(
        nuvio_app::services::party::PartyMemberStatus,
        String,
        Option<i64>,
    )>,
    last_seq: Option<(i64, String)>,
    last_seek_at: Option<std::time::Instant>,
    last_correction_at: Option<std::time::Instant>,
    mismatch_since: Option<std::time::Instant>,
    buffering_since: Option<std::time::Instant>,
    published_initial: bool,
    seek_lead_ms: i64,
    measure_seek_lead: bool,
    was_behind: bool,
    behind: bool,
    behind_ms: Option<i64>,
    nudge_rate: Option<f32>,
    prev_paused: Option<bool>,
    prev_speed: f64,
    host_note_at: Option<std::time::Instant>,
}

/// Following the video's own embedded subtitles as they play (hidden secondary track),
/// collecting their lines from snapshots on the GTK thread.
struct LiveFollow {
    collector: nuvio_core::autosync_map::AutoSyncCollector,
    sid: String,
    last_text: String,
    last_text_start: f64,
    lines_at_last_look: usize,
    base_delay_ms: i64,
    key: Option<String>,
    disabled: bool,
    running: Arc<AtomicBool>,
    stop_requested: Arc<AtomicBool>,
}

/// Whether the subtitle now selected is one built into the file (not an external/addon
/// file): such a track came timed for this file, so no sync may run against it.
fn builtin_is_selected(sid: Option<&str>, tracks: &[nuvio_player::Track]) -> bool {
    sid.and_then(|sid| sid.parse::<i64>().ok())
        .and_then(|id| {
            tracks
                .iter()
                .find(|track| track.kind == "sub" && track.id == id)
        })
        .map(|track| !track.external)
        .unwrap_or(false)
}

/// The embedded text track to listen to: a full one (not only forced lines), plain before
/// styled, in the file's language first, then English.
fn pick_secondary_sid_sync(
    tracks: &[nuvio_player::Track],
    want_lang: Option<&str>,
) -> Option<String> {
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
    for track in tracks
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

/// The first stretch from 20 s ahead holding at least six of the file's lines (by the map).
fn check_at_sync(
    map: &nuvio_core::sync_memory::SyncMap,
    cues: &[SyncCue],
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

/// Hears one stretch ahead and checks it against the followed map; the result is left for
/// the snapshot sink to apply on a later tick.
fn run_check_worker(
    check: Arc<Mutex<Option<CheckState>>>,
    engine_cache: Arc<Mutex<Option<(PathBuf, Arc<nuvio_app::whisper::WhisperEngine>)>>>,
    url: String,
    headers: Vec<(String, String)>,
    cues: Vec<SyncCue>,
    map: nuvio_core::sync_memory::SyncMap,
    at: f64,
    model_path: Option<PathBuf>,
    cancel: Arc<AtomicBool>,
) {
    let engine = model_path
        .as_ref()
        .and_then(|path| whisper_engine_for(&engine_cache, path));
    let stopped = cancel.clone();
    let outcome = match nuvio_app::audio_sync::hear_stretch_words(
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
    if diag_enabled() {
        eprintln!("[gtk4][autosync] checked ahead at {at:.0} s: {outcome:?}");
    }
    if let Ok(mut guard) = check.lock() {
        if let Some(state) = guard.as_mut() {
            state.running = false;
            state.pending = Some(outcome);
        }
    }
}

/// A page the user visited, so Back/Escape returns to where they came from (Home -> folder ->
/// details -> person...) instead of always jumping to Home.
#[derive(Clone)]
enum Page {
    Route(NavRoute),
    Details {
        content_type: String,
        id: String,
    },
    Entity {
        kind: String,
        id: i64,
        name: String,
    },
    Folder {
        collection: nuvio_app::services::collections::CollectionView,
        folder: nuvio_app::services::collections::FolderView,
    },
    SeeAll {
        title: String,
        key: String,
    },
    ServersBrowse {
        connection_id: String,
        name: String,
    },
}

pub struct GtkApp {
    window: ApplicationWindow,
    root: Stack,
    content: Stack,
    sidebar: Rc<Sidebar>,
    home: Rc<HomeScreen>,
    details: Rc<DetailsScreen>,
    search: Rc<SearchScreen>,
    library: Rc<LibraryScreen>,
    livetv: Rc<LiveTvScreen>,
    settings: Rc<SettingsScreen>,
    entity: Rc<EntityScreen>,
    folder: Rc<FolderScreen>,
    see_all: Rc<SeeAllScreen>,
    servers_browse: Rc<ServersBrowseScreen>,
    profiles: Rc<ProfilesScreen>,
    history: RefCell<Vec<Page>>,
    player_widget: FullPlayerWidget,
    trailer_popup: TrailerPopup,
    trailer_request: Cell<u64>,
    trailer_retry: RefCell<Option<(MetaTrailer, String)>>,
    core: Arc<AppCore>,
    session: Rc<RefCell<Option<PlayerSession>>>,
    playing: Rc<RefCell<Option<PlaybackItem>>>,
    video: RefCell<VideoConfig>,
    cycles: Cell<u32>,
    last: RefCell<Arc<Mutex<PlayerSnapshot>>>,
    headers: RefCell<Vec<(String, String)>>,
    video_url: RefCell<Option<String>>,
    /// Context used by the subtitle menu's addon search (set when a session opens).
    subtitle_video: RefCell<Option<nuvio_app::services::subtitles::Video>>,
    subtitle_found: RefCell<Vec<nuvio_app::services::subtitles::Found>>,
    subtitle_session: Cell<u64>,
    subtitle_searching: Cell<bool>,
    ear_target: RefCell<Option<EarTarget>>,
    ear_cancel: RefCell<Option<Arc<AtomicBool>>>,
    /// A multi-part sync map being followed as the film plays (behind the std mutex because
    /// the player snapshot sink, on mpv's event thread, ticks it).
    active_sync: Arc<Mutex<Option<nuvio_core::sync_memory::ActiveSyncMap>>>,
    /// The live player core for that sink tick (filled when a session opens).
    sync_player: Arc<Mutex<Option<Arc<nuvio_player::Player>>>>,
    ref_sync_running: Cell<bool>,
    /// A timing found by listening, checked ahead as the film plays.
    check_ahead: Arc<Mutex<Option<CheckState>>>,
    /// Whisper engine loaded for a model file, with the file it was loaded from.
    whisper_engine: Arc<Mutex<Option<(PathBuf, Arc<nuvio_app::whisper::WhisperEngine>)>>>,
    /// Following the video's own embedded subtitles as they play (GTK thread only).
    live_follow: RefCell<Option<LiveFollow>>,
    /// A fitted map a live-following worker computed, for the poll to apply.
    live_pending: Arc<Mutex<Option<nuvio_core::sync_memory::SyncMap>>>,
    /// This playback is a torrent/P2P stream (listening stays off for it).
    playing_torrent: Arc<std::sync::atomic::AtomicBool>,
    /// The viewer's timing before an automatic sync replaced it, for Undo.
    before_sync: RefCell<Option<(i64, f64, Option<String>)>>,
    live_poll_source: RefCell<Option<gtk4::glib::SourceId>>,
    /// The stream the current playback was picked from (Watch Party source sharing).
    playing_entry: RefCell<Option<StreamEntry>>,
    /// Separate audio URL of the current playback, if any (shared streams exclude it).
    playing_audio_url: RefCell<Option<String>>,
    /// Watch Party tick timer + event receivers (subscribed while a party is active).
    party_tick_source: RefCell<Option<gtk4::glib::SourceId>>,
    party_events:
        RefCell<Option<tokio::sync::broadcast::Receiver<nuvio_app::services::party::PartyEvent>>>,
    party_notices:
        RefCell<Option<tokio::sync::broadcast::Receiver<nuvio_app::services::party::PartyNotice>>>,
    party_tick: RefCell<PartyTickState>,
    party_preview_gen: Cell<u64>,
    party_preview_text: RefCell<Option<String>>,
    party_message: RefCell<Option<String>>,
    attach_info: RefCell<Option<(PathBuf, *mut std::ffi::c_void)>>,
    sync_loop: Cell<bool>,
    sync_pending: Cell<bool>,
    link_prompted: Cell<bool>,
    pip_window: RefCell<Option<gtk4::Window>>,
}

fn format_party_clock(ms: i64) -> String {
    let total = (ms.max(0) / 1000) as u64;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn playback_item_from_party_media(media: &nuvio_app::services::party::PartyMedia) -> PlaybackItem {
    PlaybackItem {
        content_type: media.kind.clone(),
        parent_meta_id: media.meta_id.clone(),
        parent_meta_type: media.meta_type.clone(),
        video_id: media
            .video_id
            .clone()
            .unwrap_or_else(|| media.meta_id.clone()),
        title: media.title.clone(),
        logo: media.logo.clone(),
        poster: media.poster.clone(),
        background: media.background.clone(),
        season_number: media.season.map(|s| s as i32),
        episode_number: media.episode.map(|e| e as i32),
        episode_title: media.episode_title.clone(),
        episode_thumbnail: None,
        release_info: None,
        provider_name: None,
        last_stream_title: None,
        original_title: None,
    }
}

fn meta_preview_from_party_media(media: &nuvio_app::services::party::PartyMedia) -> MetaPreview {
    MetaPreview {
        id: media.meta_id.clone(),
        content_type: media.meta_type.clone(),
        name: media.title.clone(),
        poster: media.poster.clone(),
        banner: media.background.clone(),
        logo: media.logo.clone(),
        poster_shape: nuvio_core::catalog::PosterShape::Poster,
        description: media.description.clone(),
        release_info: None,
        raw_release_date: None,
        imdb_rating: None,
        genres: Vec::new(),
        landscape_poster: None,
        runtime: None,
        status: None,
        raw_poster_url: None,
        raw_landscape_poster_url: None,
    }
}

/// Handles `nuvio://auth/simkl?code=…&state=…` (PKCE browser authorization).
fn handle_deep_link(core: &Arc<AppCore>, raw: &str, tx: std::sync::mpsc::Sender<String>) {
    let Ok(url) = reqwest::Url::parse(raw) else {
        return;
    };
    if url.host_str() != Some("auth") || url.path() != "/auth/simkl" {
        return;
    }
    let mut code = None;
    let mut state_value = None;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "code" => code = Some(value.into_owned()),
            "state" => state_value = Some(value.into_owned()),
            _ => {}
        }
    }
    let Some(code) = code else { return };
    let profile = core.active_profile();
    let Some(client_id) = tracking_value(core, "simkl:clientId") else {
        let _ = tx.send(t("لا يوجد معرّف عميل Simkl."));
        return;
    };
    let core = core.clone();
    std::thread::spawn(move || {
        let result = core
            .runtime
            .block_on(nuvio_app::services::tracking::simkl_complete(
                &core.app_store,
                profile,
                &client_id,
                &code,
                state_value.as_deref().unwrap_or(""),
            ));
        let message = match result {
            Ok(true) => t("✓ تم ربط Simkl."),
            Ok(false) => t("لم يكتمل ربط Simkl."),
            Err(error) => crate::gtk_ui::i18n::t_fmt("تعذّر ربط Simkl: {}", &[format!("{}", error)]),
        };
        let _ = tx.send(message);
    });
}

pub fn activate(app: &Application) {
    let window = ApplicationWindow::builder()
        .application(app)
        .title("Nuvio GTK4")
        .default_width(1400)
        .default_height(860)
        .build();
    window.add_css_class("app-root");
    // Fill the whole monitor (including over the desktop dock) so the RTL sidebar's gear and
    // profile avatar are never hidden. F11 / Escape restore the normal window.
    let key_controller = gtk4::EventControllerKey::new();
    key_controller.connect_key_pressed(|controller, key, _code, _state| {
        let Some(window) = controller
            .widget()
            .and_then(|widget| widget.downcast::<gtk4::Window>().ok())
        else {
            return glib::Propagation::Proceed;
        };
        match key {
            gtk4::gdk::Key::F11 => {
                if window.is_fullscreen() {
                    window.unfullscreen();
                } else {
                    window.fullscreen();
                }
            }
            gtk4::gdk::Key::Escape if window.is_fullscreen() => window.unfullscreen(),
            _ => {}
        }
        glib::Propagation::Proceed
    });
    window.add_controller(key_controller);

    let root = Stack::new();
    root.set_transition_type(StackTransitionType::Crossfade);
    root.set_transition_duration(180);

    let session: Rc<RefCell<Option<PlayerSession>>> = Rc::new(RefCell::new(None));
    // The widget callbacks are created before `GtkApp`; they reach it through this slot.
    let app_slot: Rc<RefCell<Option<Rc<GtkApp>>>> = Rc::new(RefCell::new(None));

    let player_widget = FullPlayerWidget::new(
        {
            let session = session.clone();
            move |command| {
                if let Some(player) = session.borrow().as_ref() {
                    player.send(command);
                }
            }
        },
        {
            let app_slot = app_slot.clone();
            move || {
                if let Some(state) = app_slot.borrow().as_ref() {
                    state.root.set_visible_child_name("shell");
                    state.close_player();
                }
            }
        },
        {
            let app_slot = app_slot.clone();
            move || {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.start_or_cancel_ear_sync();
                }
            }
        },
        {
            let app_slot = app_slot.clone();
            move || {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.start_reference_sync(true);
                }
            }
        },
        {
            let app_slot = app_slot.clone();
            move || {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.toggle_pip();
                }
            }
        },
        {
            let app_slot = app_slot.clone();
            move || {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.reopen_sources();
                }
            }
        },
        {
            let app_slot = app_slot.clone();
            move |position: f64| {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.submit_intro_dialog(position);
                }
            }
        },
        {
            let app_slot = app_slot.clone();
            move || {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.search_subtitles();
                }
            }
        },
        {
            let app_slot = app_slot.clone();
            move |index: usize| {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.load_subtitle(index);
                }
            }
        },
        {
            let app_slot = app_slot.clone();
            move |settings: nuvio_store::settings::SubtitleSettings| {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.change_subtitle_settings(settings);
                }
            }
        },
        {
            let app_slot = app_slot.clone();
            move || {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.undo_sync();
                }
            }
        },
        {
            let slot = |app_slot: &Rc<RefCell<Option<Rc<GtkApp>>>>| app_slot.clone();
            let mk = |f: fn(&Rc<GtkApp>)| {
                let app_slot = slot(&app_slot);
                move || {
                    if let Some(state) = app_slot.borrow().clone() {
                        f(&state);
                    }
                }
            };
            crate::gtk_ui::player_menus::PartyCallbacks {
                refresh: Rc::new(mk(|state| state.refresh_party_panel())),
                create: Rc::new(mk(|state| state.party_create())),
                join: {
                    let app_slot = slot(&app_slot);
                    Rc::new(move |code: String| {
                        if let Some(state) = app_slot.borrow().clone() {
                            state.party_join(code);
                        }
                    })
                },
                preview: {
                    let app_slot = slot(&app_slot);
                    Rc::new(move |code: String| {
                        if let Some(state) = app_slot.borrow().clone() {
                            state.party_preview(code);
                        }
                    })
                },
                leave: Rc::new(mk(|state| state.party_leave())),
                end: Rc::new(mk(|state| state.party_end())),
                remove: {
                    let app_slot = slot(&app_slot);
                    Rc::new(move |member_id: String| {
                        if let Some(state) = app_slot.borrow().clone() {
                            state.core.party.remove_member(member_id);
                            state.refresh_party_panel();
                        }
                    })
                },
                host_only: {
                    let app_slot = slot(&app_slot);
                    Rc::new(move |enabled: bool| {
                        if let Some(state) = app_slot.borrow().clone() {
                            state.core.party.set_host_only(enabled);
                        }
                    })
                },
                sharing: {
                    let app_slot = slot(&app_slot);
                    Rc::new(move |enabled: bool| {
                        if let Some(state) = app_slot.borrow().clone() {
                            state.core.party.set_sharing(enabled);
                        }
                    })
                },
                catch_up: Rc::new(mk(|state| state.party_catch_up())),
                watch_with_party: Rc::new(mk(|state| state.party_watch_with_party())),
                switch_media: Rc::new(mk(|state| state.party_switch_media())),
                send_chat: {
                    let app_slot = slot(&app_slot);
                    Rc::new(move |text: String| {
                        if let Some(state) = app_slot.borrow().clone() {
                            state.core.party.send_chat(&text);
                        }
                    })
                },
                retry_chat: {
                    let app_slot = slot(&app_slot);
                    Rc::new(move |key: String| {
                        if let Some(state) = app_slot.borrow().clone() {
                            state.core.party.retry_chat(key);
                        }
                    })
                },
                chat_open: {
                    let app_slot = slot(&app_slot);
                    Rc::new(move |open: bool| {
                        if let Some(state) = app_slot.borrow().clone() {
                            state.core.party.set_chat_open(open);
                        }
                    })
                },
            }
        },
    );

    let core = AppCore::new();
    let lang = crate::gtk_ui::i18n::language(&core);
    crate::gtk_ui::i18n::set_language(lang);

    let trailer_popup = TrailerPopup::new(
        core.clone(),
        {
            let app_slot = app_slot.clone();
            move || {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.on_trailer_closed();
                }
            }
        },
        {
            let app_slot = app_slot.clone();
            move || {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.retry_trailer();
                }
            }
        },
    );

    let home = HomeScreen::new(
        core.clone(),
        {
            let app_slot = app_slot.clone();
            Rc::new(move |item: MetaPreview| {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.preview(item);
                }
            })
        },
        {
            let app_slot = app_slot.clone();
            Rc::new(move |item: MetaPreview| {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.preview(item);
                }
            })
        },
        {
            let app_slot = app_slot.clone();
            Rc::new(move |entry: ProgressEntry| {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.continue_watching(entry);
                }
            })
        },
        {
            let app_slot = app_slot.clone();
            Rc::new(move |collection, folder| {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.open_folder(collection, folder);
                }
            })
        },
        {
            let app_slot = app_slot.clone();
            Rc::new(move |title: String, key: String| {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.open_see_all(&title, &key);
                }
            })
        },
    );

    // Details screen is created before the app state; its callbacks reach it through the slot.
    let details = DetailsScreen::new(
        core.clone(),
        {
            let app_slot = app_slot.clone();
            Rc::new(move || {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.go_back();
                }
            })
        },
        {
            let app_slot = app_slot.clone();
            Rc::new(move |item: PlaybackItem| {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.play_item(item);
                }
            })
        },
        {
            let app_slot = app_slot.clone();
            Rc::new(move |item: MetaPreview| {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.preview(item);
                }
            })
        },
        {
            let app_slot = app_slot.clone();
            Rc::new(move |trailer: MetaTrailer, content_title: String| {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.play_trailer(trailer, content_title);
                }
            })
        },
        {
            let app_slot = app_slot.clone();
            Rc::new(move |kind: &str, id: i64, name: &str| {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.open_entity(kind, id, name);
                }
            })
        },
    );

    let search = SearchScreen::new(core.clone(), {
        let app_slot = app_slot.clone();
        Rc::new(move |item: MetaPreview| {
            let state = app_slot.borrow().clone();
            if let Some(state) = state {
                state.preview(item);
            }
        })
    });

    let library = LibraryScreen::new(
        core.clone(),
        {
            let app_slot = app_slot.clone();
            Rc::new(move |item: MetaPreview| {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.preview(item);
                }
            })
        },
        {
            let app_slot = app_slot.clone();
            Rc::new(move |entry: ProgressEntry| {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.continue_watching(entry);
                }
            })
        },
    );

    let sidebar_root: Rc<RefCell<Option<gtk4::Box>>> = Rc::new(RefCell::new(None));
    let livetv = LiveTvScreen::new(
        core.clone(),
        {
            let app_slot = app_slot.clone();
            Rc::new(move |channel: Channel| {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.play_channel(channel);
                }
            })
        },
        sidebar_root.clone(),
    );

    let settings = SettingsScreen::new(
        core.clone(),
        {
            let app_slot = app_slot.clone();
            Rc::new(move |url: String, title: String| {
                if let Some(state) = app_slot.borrow().as_ref() {
                    if let Err(error) = state.play_url(url, title) {
                        state.alert(
                            "Usenet",
                            &crate::gtk_ui::i18n::t_fmt(
                                "تعذّر فتح البث: {}",
                                &[format!("{}", error)],
                            ),
                        );
                    }
                }
            })
        },
        {
            let app_slot = app_slot.clone();
            Rc::new(move |connection_id: String, name: String| {
                if let Some(state) = app_slot.borrow().clone() {
                    state.open_servers_browse(&connection_id, &name);
                }
            })
        },
        lang,
    );
    let folder = FolderScreen::new(
        core.clone(),
        {
            let app_slot = app_slot.clone();
            Rc::new(move |item: MetaPreview| {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.preview(item);
                }
            })
        },
        {
            let app_slot = app_slot.clone();
            Rc::new(move || {
                if let Some(state) = app_slot.borrow().clone() {
                    state.go_back();
                }
            })
        },
    );
    let entity = EntityScreen::new(
        core.clone(),
        {
            let app_slot = app_slot.clone();
            Rc::new(move |item: MetaPreview| {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.preview(item);
                }
            })
        },
        {
            let app_slot = app_slot.clone();
            Rc::new(move || {
                if let Some(state) = app_slot.borrow().clone() {
                    state.go_back();
                }
            })
        },
    );

    let see_all = SeeAllScreen::new(
        core.clone(),
        {
            let app_slot = app_slot.clone();
            Rc::new(move |item: MetaPreview| {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.preview(item);
                }
            })
        },
        {
            let app_slot = app_slot.clone();
            Rc::new(move || {
                if let Some(state) = app_slot.borrow().clone() {
                    state.go_back();
                }
            })
        },
    );
    let servers_browse = ServersBrowseScreen::new(
        core.clone(),
        {
            let app_slot = app_slot.clone();
            Rc::new(move |connection_id: String, item: MetaPreview| {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.play_server_item(&connection_id, item);
                }
            })
        },
        {
            let app_slot = app_slot.clone();
            Rc::new(move || {
                if let Some(state) = app_slot.borrow().clone() {
                    state.go_back();
                }
            })
        },
    );
    let profiles = ProfilesScreen::new(core.clone(), {
        let app_slot = app_slot.clone();
        Rc::new(move || {
            let state = app_slot.borrow().clone();
            if let Some(state) = state {
                state.profile_selected();
            }
        })
    });
    let welcome = WelcomeScreen::new(core.clone(), {
        let app_slot = app_slot.clone();
        Rc::new(move || {
            let state = app_slot.borrow().clone();
            if let Some(state) = state {
                state.profiles.reload();
                state.root.set_visible_child_name("profiles");
                state.profiles.root.grab_focus();
                state.ensure_sync_loop();
            }
        })
    });

    let content = Stack::new();
    content.set_transition_type(StackTransitionType::Crossfade);
    content.set_transition_duration(140);
    content.set_hexpand(true);
    content.set_vexpand(true);
    content.add_named(&home.root, Some("home"));
    content.add_named(&details.root, Some("details"));
    content.add_named(&search.root, Some("search"));
    content.add_named(&library.root, Some("library"));
    content.add_named(&livetv.root, Some("livetv"));
    content.add_named(&settings.root, Some("settings"));
    content.add_named(&entity.root, Some("entity"));
    content.add_named(&folder.root, Some("folder"));
    content.add_named(&see_all.root, Some("see_all"));
    content.add_named(&servers_browse.root, Some("servers_browse"));

    let sidebar = Sidebar::new(
        {
            let app_slot = app_slot.clone();
            move |route| {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.history.borrow_mut().clear();
                    state.navigate(route);
                }
            }
        },
        {
            let app_slot = app_slot.clone();
            move || {
                let state = app_slot.borrow().clone();
                if let Some(state) = state {
                    state.show_profile_menu();
                }
            }
        },
        lang,
    );

    *sidebar_root.borrow_mut() = Some(sidebar.root.clone());
    let shell = GtkBox::new(Orientation::Horizontal, 0);
    shell.add_css_class("shell");
    shell.set_direction(crate::gtk_ui::i18n::text_direction());
    shell.append(&sidebar.root);
    shell.append(&content);

    root.add_named(&shell, Some("shell"));
    root.add_named(&player_widget.root, Some("player"));
    root.add_named(&profiles.root, Some("profiles"));
    root.add_named(&welcome.root, Some("welcome"));
    let window_root = gtk4::Overlay::new();
    window_root.set_child(Some(&root));
    window_root.add_overlay(&trailer_popup.root);
    window.set_child(Some(&window_root));

    let state = Rc::new(GtkApp {
        window: window.clone(),
        root: root.clone(),
        content: content.clone(),
        sidebar: sidebar.clone(),
        home: home.clone(),
        details: details.clone(),
        search: search.clone(),
        library: library.clone(),
        livetv: livetv.clone(),
        settings: settings.clone(),
        entity: entity.clone(),
        folder: folder.clone(),
        see_all: see_all.clone(),
        servers_browse: servers_browse.clone(),
        profiles: profiles.clone(),
        history: RefCell::new(Vec::new()),
        player_widget,
        trailer_popup,
        trailer_request: Cell::new(0),
        trailer_retry: RefCell::new(None),
        core: core.clone(),
        session,
        playing: Rc::new(RefCell::new(None)),
        video: RefCell::new(VideoConfig::default()),
        cycles: Cell::new(0),
        last: RefCell::new(Arc::new(Mutex::new(PlayerSnapshot::default()))),
        headers: RefCell::new(Vec::new()),
        video_url: RefCell::new(None),
        subtitle_video: RefCell::new(None),
        subtitle_found: RefCell::new(Vec::new()),
        subtitle_session: Cell::new(0),
        subtitle_searching: Cell::new(false),
        ear_target: RefCell::new(None),
        ear_cancel: RefCell::new(None),
        active_sync: Arc::new(Mutex::new(None)),
        sync_player: Arc::new(Mutex::new(None)),
        ref_sync_running: Cell::new(false),
        check_ahead: Arc::new(Mutex::new(None)),
        whisper_engine: Arc::new(Mutex::new(None)),
        live_follow: RefCell::new(None),
        live_pending: Arc::new(Mutex::new(None)),
        playing_torrent: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        before_sync: RefCell::new(None),
        live_poll_source: RefCell::new(None),
        playing_entry: RefCell::new(None),
        playing_audio_url: RefCell::new(None),
        party_tick_source: RefCell::new(None),
        party_events: RefCell::new(None),
        party_notices: RefCell::new(None),
        party_tick: RefCell::new(PartyTickState::default()),
        party_preview_gen: Cell::new(0),
        party_preview_text: RefCell::new(None),
        party_message: RefCell::new(None),
        attach_info: RefCell::new(None),
        pip_window: RefCell::new(None),
        sync_loop: Cell::new(false),
        sync_pending: Cell::new(false),
        link_prompted: Cell::new(false),
    });
    *app_slot.borrow_mut() = Some(state.clone());
    {
        // Spatial keyboard navigation and the desktop shortcuts, as the web `input/navigation.ts`:
        // arrows move the focus, Ctrl+K searches, Ctrl+B reaches the rail, Ctrl+Tab cycles tabs,
        // Escape leaves details/folders. The player keeps its own keys.
        crate::gtk_ui::keynav::install(&window);
        let keys = state.clone();
        let controller = gtk4::EventControllerKey::new();
        controller.set_propagation_phase(gtk4::PropagationPhase::Capture);
        controller.connect_key_pressed(move |_, key, _, modifiers| keys.on_key(key, modifiers));
        window.add_controller(controller);
    }
    // Sync with the Nuvio account even while the profile chooser is visible, so profiles created
    // on another device appear without entering a local profile first.
    state.ensure_sync_loop();

    {
        let state = state.clone();
        window.connect_close_request(move |_| {
            state.trailer_popup.stop();
            state.livetv.stop_preview();
            state.close_player();
            glib::Propagation::Proceed
        });
    }

    // Always start on the "who is watching?" chooser — the saved active profile is only used to
    // highlight the current card and to load its PIN lock, never to skip the chooser.
    let welcome_needed = core.app_store.read::<bool>("welcome-seen").ok().flatten() != Some(true);
    // Automated checks: start on the active profile and optionally open a tab.
    if std::env::var_os("NUVIO_GTK_AUTOSTART").is_some() {
        state.profile_selected();
        if std::env::var_os("NUVIO_GTK_OPEN_PLUGINS").is_some() {
            state.navigate(NavRoute::Settings);
            state.settings.show_page("plugins");
        }
        if std::env::var_os("NUVIO_GTK_OPEN_LIVE").is_some() {
            state.navigate(NavRoute::LiveTv);
            if std::env::var_os("NUVIO_GTK_OPEN_MOVIES").is_some() {
                state.livetv.show_section(Section::Movies);
            } else if std::env::var_os("NUVIO_GTK_OPEN_SERIES").is_some() {
                state.livetv.show_section(Section::Series);
            } else if std::env::var_os("NUVIO_GTK_OPEN_MATCHES").is_some() {
                let state = state.clone();
                glib::timeout_add_seconds_local_once(12, move || state.livetv.open_matches());
            }
        }
    } else if welcome_needed {
        root.set_visible_child_name("welcome");
        welcome.root.grab_focus();
    } else if let Some(index) = core.locked_active() {
        profiles.reload();
        profiles.show_pin_for(index);
        root.set_visible_child_name("profiles");
        profiles.root.grab_focus();
    } else {
        profiles.reload();
        root.set_visible_child_name("profiles");
        profiles.root.grab_focus();
    }

    window.present();
    // Open as a normal installed desktop app: maximise into the work area but keep the window
    // decorations and the dock/taskbar, like the original Nuvio. F11 still toggles true fullscreen.
    window.maximize();
    // Windows can ignore `maximize()` before the surface is mapped; retry once it is on screen.
    let maximized_once = window.clone();
    glib::timeout_add_local_once(Duration::from_millis(150), move || {
        if !maximized_once.is_maximized() && !maximized_once.is_fullscreen() {
            maximized_once.maximize();
        }
    });

    // nuvio:// deep links: pass OAuth callbacks to the tracking service on a worker thread.
    let (link_tx, link_rx) = std::sync::mpsc::channel::<String>();
    let link_rx = Arc::new(std::sync::Mutex::new(link_rx));
    {
        let alert_state = state.clone();
        let receiver = link_rx.clone();
        glib::timeout_add_local(Duration::from_millis(50), move || {
            if let Ok(receiver) = receiver.lock() {
                while let Ok(message) = receiver.try_recv() {
                    alert_state.alert(&t("رابط Nuvio"), &message);
                }
            }
            glib::ControlFlow::Continue
        });
    }
    {
        let core_for_links = core.clone();
        crate::set_deep_link_handler(move |url| {
            handle_deep_link(&core_for_links, &url, link_tx.clone());
        });
    }
    for link in crate::deep_links() {
        crate::deliver_deep_link(link.clone());
    }

    // Automated harness: loads the test file, checks that playback really advanced and exits
    // with status 0/1. `NUVIO_GTK_SELFTEST=1` is meant for CI, never for normal use.
    if std::env::var_os("NUVIO_GTK_SELFTEST").is_some() {
        let state = state.clone();
        glib::timeout_add_seconds_local_once(12, move || {
            let snapshot = state
                .last
                .borrow()
                .lock()
                .ok()
                .map(|snapshot| snapshot.clone())
                .unwrap_or_default();
            let ok = snapshot.loaded && snapshot.time_pos > 1.0 && snapshot.error.is_none();
            eprintln!(
                "[gtk4][selftest] loaded={} t={:.2}/{:.2} hwdec={:?} fps={:.2} dropped={} error={:?} => {}",
                snapshot.loaded,
                snapshot.time_pos,
                snapshot.duration,
                snapshot.hwdec_current,
                snapshot.fps,
                snapshot.dropped_frames,
                snapshot.error,
                if ok { "PASS" } else { "FAIL" }
            );
            state.close_player();
            state.window.close();
            if !ok {
                std::process::exit(1);
            }
        });
    }

    if let Some(path) = std::env::var_os("NUVIO_GTK_TEST_FILE").map(PathBuf::from) {
        let state = state.clone();
        glib::timeout_add_local_once(Duration::from_millis(300), move || {
            if let Err(error) = state.play_file(path) {
                eprintln!("[gtk4] test file: {error}");
            }
        });
    }
}

impl GtkApp {
    fn profile_selected(self: &Rc<Self>) {
        self.ensure_sync_loop();
        // Everything loaded from the old profile must go with it. `AddonContext` caches the
        // active profile's addon list (and the profile id used for settings/collections), so
        // without this Home, catalogs, search, details and Live TV keep showing the previous
        // profile until a manual sync happens to invalidate the cache.
        self.close_player();
        self.core.addons.invalidate();
        self.core.streams.clear();
        let profile = self
            .core
            .app_store
            .profiles()
            .ok()
            .and_then(|profiles| profiles.get(profiles.active).cloned());
        if let Some(profile) = profile {
            self.sidebar.set_profile(&profile);
        }
        // Screens cache the previous profile's data; reload them on their next visit.
        self.library.invalidate();
        self.livetv.invalidate();
        self.search.invalidate();
        self.settings.invalidate();
        self.home.invalidate();
        self.history.borrow_mut().clear();
        self.root.set_visible_child_name("shell");
        self.navigate(NavRoute::Home);
        // The desktop client syncs on every switch: pull the newly selected profile's
        // account data instead of waiting for the five-minute timer.
        self.request_sync();
    }

    /// Background account sync (initial run + every 5 minutes), like the desktop's SyncManager.
    fn ensure_sync_loop(self: &Rc<Self>) {
        if self.sync_loop.replace(true) {
            return;
        }
        let state = self.clone();
        glib::timeout_add_seconds_local_once(8, move || state.sync_once());
        let state = self.clone();
        glib::timeout_add_seconds_local(300, move || {
            state.sync_once();
            glib::ControlFlow::Continue
        });
    }

    /// Debounced sync request for a local change (profile switch, addon edit, sign-in).
    fn request_sync(self: &Rc<Self>) {
        if self.sync_pending.replace(true) {
            return;
        }
        let state = self.clone();
        glib::timeout_add_seconds_local_once(1, move || {
            state.sync_pending.set(false);
            state.sync_once();
        });
    }

    fn sync_once(self: &Rc<Self>) {
        self.sync_with(false);
    }

    fn sync_with(self: &Rc<Self>, confirm_link: bool) {
        let status = self.core.account.status();
        if !status.configured || !status.signed_in {
            return;
        }
        let core = self.core.clone();
        let state = self.clone();
        run_blocking(
            "nuvio-sync",
            move || {
                core.runtime
                    .block_on(core.account.sync(core.active_profile(), confirm_link))
                    .map_err(|error| error.to_string())
            },
            move |result| match result {
                Ok(report) => {
                    if report
                        .changed
                        .iter()
                        .any(|key| key == "addons" || key == "profiles")
                    {
                        state.core.addons.invalidate();
                        // The account may have created or renamed profiles: refresh the gate and
                        // the sidebar without waiting for the next launch.
                        state.core.lock_if_protected();
                        state.profiles.reload();
                        state.refresh_profiles_ui();
                    }
                    if report
                        .changed
                        .iter()
                        .any(|key| key == "library" || key == "progress" || key == "watched")
                    {
                        state.library.invalidate();
                        // Rebuilt on the next visit: reloading now would reset the scroll
                        // position of a Home the user is reading (sync runs every 5 minutes).
                        state.home.invalidate();
                    }
                }
                Err(error) => {
                    if !confirm_link && state.core.account.status().state == "needsReview" {
                        state.ask_sync_link();
                    } else {
                        eprintln!("[gtk4] sync: {error}");
                    }
                }
            },
        );
    }

    /// First sync of this computer with the account: the web asks before replacing local data.
    fn ask_sync_link(self: &Rc<Self>) {
        if self.link_prompted.replace(true) {
            return;
        }
        let dialog = gtk4::AlertDialog::builder()
            .message(&t("ربط هذا الجهاز بحساب Nuvio؟"))
            .detail(&t(
                "ستُنسخ بروفايلاتك وإعداداتك ومكتبتك من الحساب إلى هذا الجهاز بعد نسخة احتياطية.",
            ))
            .buttons([t("إلغاء"), t("ربط")])
            .build();
        let state = self.clone();
        let window = self.window.clone();
        dialog.choose(Some(&window), gtk4::gio::Cancellable::NONE, move |result| {
            if result == Ok(1) {
                state.sync_with(true);
            }
        });
    }

    fn navigate(self: &Rc<Self>, route: NavRoute) {
        self.content.set_visible_child_name(route.stack_name());
        self.sidebar.set_active(route);
        // Expensive screens load the first time they are opened, not at app start.
        match route {
            NavRoute::LiveTv => self.livetv.ensure_loaded(),
            _ => self.livetv.stop_preview(),
        }
        match route {
            NavRoute::Home => self.home.ensure_loaded(),
            NavRoute::Search => self.search.ensure_loaded(),
            NavRoute::Library => self.library.ensure_loaded(),
            NavRoute::Settings => self.settings.ensure_open(),
            _ => {}
        }
    }

    /// Ctrl+Tab / Ctrl+Shift+Tab: cycle the rail's tabs like the web build.
    fn cycle_tab(self: &Rc<Self>, forward: bool) {
        const TABS: [NavRoute; 5] = [
            NavRoute::Home,
            NavRoute::LiveTv,
            NavRoute::Search,
            NavRoute::Library,
            NavRoute::Settings,
        ];
        let current = self.content.visible_child_name();
        let position = current
            .as_deref()
            .and_then(|name| TABS.iter().position(|route| route.stack_name() == name));
        let length = TABS.len() as i32;
        let next = match position {
            Some(index) => (index as i32 + if forward { 1 } else { -1 } + length) % length,
            None => 0,
        } as usize;
        let route = TABS[next];
        self.history.borrow_mut().clear();
        self.navigate(route);
        self.sidebar.focus_route(route);
    }

    /// One pass over the keyboard: shortcuts first, then the spatial arrow navigation. Returns
    /// `Stop` only for keys this handler owns, so the player, entries, sliders and dialogs keep
    /// their own behaviour.
    fn on_key(
        self: &Rc<Self>,
        key: gtk4::gdk::Key,
        modifiers: gtk4::gdk::ModifierType,
    ) -> glib::Propagation {
        use crate::gtk_ui::keynav;
        use gtk4::gdk::ModifierType;
        if self.trailer_popup.is_open() {
            match key {
                gtk4::gdk::Key::Escape => {
                    if self.trailer_popup.is_fullscreen() {
                        self.trailer_popup.toggle_fullscreen();
                    } else {
                        self.close_trailer();
                    }
                    return glib::Propagation::Stop;
                }
                gtk4::gdk::Key::space | gtk4::gdk::Key::Return | gtk4::gdk::Key::k
                | gtk4::gdk::Key::K => {
                    self.trailer_popup.toggle_pause();
                    return glib::Propagation::Stop;
                }
                gtk4::gdk::Key::Left => {
                    self.trailer_popup.seek_relative(-5.0);
                    return glib::Propagation::Stop;
                }
                gtk4::gdk::Key::Right => {
                    self.trailer_popup.seek_relative(5.0);
                    return glib::Propagation::Stop;
                }
                gtk4::gdk::Key::m | gtk4::gdk::Key::M => {
                    self.trailer_popup.toggle_mute();
                    return glib::Propagation::Stop;
                }
                gtk4::gdk::Key::f | gtk4::gdk::Key::F => {
                    self.trailer_popup.toggle_fullscreen();
                    return glib::Propagation::Stop;
                }
                _ => return glib::Propagation::Proceed,
            }
        }
        let root = self.root.visible_child_name();
        if self.pip_window.borrow().is_some()
            && matches!(key, gtk4::gdk::Key::p | gtk4::gdk::Key::P)
            && !keynav::keeps_arrows(&self.window)
        {
            self.close_pip();
            return glib::Propagation::Stop;
        }
        if root.as_deref() == Some("player") {
            return glib::Propagation::Proceed;
        }
        let shell = root.as_deref() == Some("shell");
        // macOS uses Command (META) for the app shortcuts; Ctrl still works for muscle memory.
        #[cfg(target_os = "macos")]
        let control = modifiers.contains(ModifierType::CONTROL_MASK) || modifiers.contains(ModifierType::META_MASK);
        #[cfg(not(target_os = "macos"))]
        let control = modifiers.contains(ModifierType::CONTROL_MASK);
        let shift = modifiers.contains(ModifierType::SHIFT_MASK);

        if shell && control {
            match key {
                gtk4::gdk::Key::k | gtk4::gdk::Key::K => {
                    self.navigate(NavRoute::Search);
                    self.search.focus_entry();
                    keynav::keyboard_input(&self.window);
                    return glib::Propagation::Stop;
                }
                gtk4::gdk::Key::b | gtk4::gdk::Key::B => {
                    self.sidebar.focus_first();
                    keynav::keyboard_input(&self.window);
                    return glib::Propagation::Stop;
                }
                gtk4::gdk::Key::Tab | gtk4::gdk::Key::ISO_Left_Tab => {
                    self.cycle_tab(!shift);
                    keynav::keyboard_input(&self.window);
                    return glib::Propagation::Stop;
                }
                _ => {}
            }
        }

        if key == gtk4::gdk::Key::Escape {
            // Fullscreen keeps Escape for itself (the window controller below).
            if shell && !self.window.is_fullscreen() {
                let name = self.content.visible_child_name();
                if matches!(
                    name.as_deref(),
                    Some("details" | "entity" | "folder" | "see_all" | "servers_browse")
                ) {
                    self.go_back();
                    keynav::keyboard_input(&self.window);
                    return glib::Propagation::Stop;
                }
            }
            return glib::Propagation::Proceed;
        }

        let Some(direction) = keynav::Direction::from_key(key) else {
            return glib::Propagation::Proceed;
        };
        if keynav::keeps_arrows(&self.window) {
            return glib::Propagation::Proceed;
        }
        let Some(reference) = self.root.visible_child() else {
            return glib::Propagation::Proceed;
        };
        let content = if shell {
            self.content.visible_child()
        } else {
            None
        };
        let sidebar = if shell {
            Some(self.sidebar.root.clone().upcast::<gtk4::Widget>())
        } else {
            None
        };
        if keynav::move_focus(
            &self.window,
            &reference,
            content.as_ref(),
            sidebar.as_ref(),
            direction,
        ) {
            keynav::keyboard_input(&self.window);
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    }

    fn show_profiles(&self) {
        self.profiles.reload();
        self.root.set_visible_child_name("profiles");
        self.profiles.root.grab_focus();
    }

    /// The sidebar avatar opens the web's profile popover (switch / manage), not the full gate.
    fn show_profile_menu(self: &Rc<Self>) {
        let popover = gtk4::Popover::new();
        popover.add_css_class("profile-menu");
        popover.set_parent(self.sidebar.profile_button());

        let content = GtkBox::new(Orientation::Vertical, 2);
        content.set_direction(crate::gtk_ui::i18n::text_direction());
        let title = Label::new(Some(&t("من يشاهد؟")));
        title.add_css_class("profile-menu-title");
        title.add_css_class("muted");
        title.set_xalign(crate::gtk_ui::i18n::start_align());
        title.set_halign(gtk4::Align::Fill);
        content.append(&title);

        if let Ok(profiles) = self.core.app_store.profiles() {
            for profile in &profiles.profiles {
                let row = Button::new();
                row.add_css_class("profile-option");
                if profile.index == profiles.active {
                    row.add_css_class("active");
                }
                let line = GtkBox::new(Orientation::Horizontal, 12);
                line.set_direction(crate::gtk_ui::i18n::text_direction());
                let circle = Label::new(Some(&initial(&profile.name)));
                circle.add_css_class("avatar");
                circle.add_css_class("profile-option-avatar");
                circle.set_halign(gtk4::Align::Center);
                circle.set_valign(gtk4::Align::Center);
                circle.set_size_request(crate::gtk_ui::px(34), crate::gtk_ui::px(34));
                apply_color(&circle, &profile.avatar_color_hex);
                let name = Label::new(Some(&profile.name));
                name.add_css_class("profile-option-name");
                name.set_xalign(crate::gtk_ui::i18n::start_align());
                name.set_halign(gtk4::Align::Fill);
                name.set_hexpand(true);
                line.append(&name);
                let marker = Label::new(Some(if profile.pin_enabled {
                    "🔒"
                } else if profile.index == profiles.active {
                    "✓"
                } else {
                    ""
                }));
                marker.add_css_class("profile-check");
                line.append(&marker);
                line.append(&circle);
                row.set_child(Some(&line));
                let state = self.clone();
                let popover_close = popover.clone();
                let index = profile.index;
                row.connect_clicked(move |_| {
                    popover_close.popdown();
                    state.switch_profile_from_menu(index);
                });
                content.append(&row);
            }
        }

        let manage = Button::with_label(&t("إدارة البروفايلات"));
        manage.add_css_class("profile-option");
        manage.add_css_class("manage");
        {
            let state = self.clone();
            let popover_close = popover.clone();
            manage.connect_clicked(move |_| {
                popover_close.popdown();
                state.show_profile_manager();
            });
        }
        content.append(&manage);
        popover.set_child(Some(&content));
        // A popover parented to the rail button must be unparented when it closes: otherwise every
        // open left another popover (with a stale profile list) attached to the same button.
        {
            let popover = popover.clone();
            let closing = popover.clone();
            popover.connect_closed(move |_| closing.unparent());
        }
        popover.popup();
    }

    fn show_profile_manager(self: &Rc<Self>) {
        let window = gtk4::Window::builder()
            .title(&t("إدارة البروفايلات"))
            .transient_for(&self.window)
            .modal(true)
            .default_width(540)
            .default_height(620)
            .build();
        let root = GtkBox::new(Orientation::Vertical, 10);
        root.set_direction(crate::gtk_ui::i18n::text_direction());
        root.set_margin_top(14);
        root.set_margin_bottom(14);
        root.set_margin_start(16);
        root.set_margin_end(16);
        let list = GtkBox::new(Orientation::Vertical, 8);
        list.set_direction(crate::gtk_ui::i18n::text_direction());
        let scroll = gtk4::ScrolledWindow::builder()
            .vexpand(true)
            .child(&list)
            .build();
        root.append(&scroll);

        let profiles = self.core.app_store.profiles().unwrap_or_default();
        for profile in profiles.profiles.clone() {
            let row = GtkBox::new(Orientation::Horizontal, 6);
            row.set_direction(crate::gtk_ui::i18n::text_direction());
            let name = Entry::new();
            name.set_text(&profile.name);
            name.set_hexpand(true);
            let color = Entry::new();
            color.set_text(&profile.avatar_color_hex);
            color.set_width_chars(9);
            let save = Button::with_label(&t("حفظ"));
            save.add_css_class("secondary");
            let delete = Button::with_label(&t("حذف"));
            delete.add_css_class("secondary");
            delete.set_sensitive(profile.index != 1);
            {
                let core = self.core.clone();
                let name = name.clone();
                let color = color.clone();
                let uses = profile.uses_primary_addons;
                let window = window.clone();
                let index = profile.index;
                save.connect_clicked(move |_| {
                    let _ = core
                        .app_store
                        .update_profile(index, &name.text(), &color.text(), uses);
                    window.close();
                });
            }
            {
                let core = self.core.clone();
                let window = window.clone();
                let index = profile.index;
                delete.connect_clicked(move |_| {
                    let _ = core.app_store.delete_profile(index);
                    window.close();
                });
            }
            row.append(&delete);
            row.append(&save);
            row.append(&color);
            row.append(&name);
            list.append(&row);
        }

        let add_row = GtkBox::new(Orientation::Horizontal, 6);
        add_row.set_direction(crate::gtk_ui::i18n::text_direction());
        let new_name = Entry::new();
        new_name.set_placeholder_text(Some(&t("اسم بروفايل جديد")));
        new_name.set_hexpand(true);
        let new_color = Entry::new();
        new_color.set_text("#3d7bfd");
        new_color.set_width_chars(9);
        let create = Button::with_label(&t("إنشاء"));
        create.add_css_class("primary");
        {
            let core = self.core.clone();
            let window = window.clone();
            let new_name_field = new_name.clone();
            let new_color_field = new_color.clone();
            create.connect_clicked(move |_| {
                let name = new_name_field.text().trim().to_string();
                if name.is_empty() {
                    return;
                }
                let _ = core
                    .app_store
                    .create_profile(&name, &new_color_field.text(), false);
                window.close();
            });
        }
        add_row.append(&create);
        add_row.append(&new_color);
        add_row.append(&new_name);
        root.append(&add_row);
        window.set_child(Some(&root));
        {
            let state = self.clone();
            window.connect_destroy(move |_| state.refresh_profiles_ui());
        }
        window.present();
    }

    fn refresh_profiles_ui(&self) {
        self.profiles.reload();
        if let Ok(profiles) = self.core.app_store.profiles() {
            if let Some(profile) = profiles.get(profiles.active) {
                self.sidebar.set_profile(profile);
            }
        }
    }

    fn switch_profile_from_menu(self: &Rc<Self>, index: i64) {
        let profiles = match self.core.app_store.profiles() {
            Ok(profiles) => profiles,
            Err(error) => {
                self.alert(
                    &t("تعذّر تبديل البروفايل"),
                    &crate::gtk_ui::i18n::localize(&error.to_string()),
                );
                return;
            }
        };
        let Some(profile) = profiles.get(index) else {
            return;
        };
        let unlocked = self
            .core
            .pin_gate
            .lock()
            .expect("pin gate")
            .unlocked
            .contains(&index);
        if profile.pin_enabled && !unlocked {
            self.show_profiles();
            self.profiles.show_pin_for(index);
            return;
        }
        match self.core.app_store.set_active_profile(index) {
            Ok(Ok(_)) => {
                self.core
                    .pin_gate
                    .lock()
                    .expect("pin gate")
                    .unlocked
                    .remove(&index);
                self.profile_selected();
            }
            Ok(Err(error)) => self.alert(
                &t("تعذّر تبديل البروفايل"),
                &crate::gtk_ui::i18n::localize(&error.to_string()),
            ),
            Err(error) => self.alert(
                &t("تعذّر حفظ البروفايل"),
                &crate::gtk_ui::i18n::localize(&error.to_string()),
            ),
        }
    }

    fn play_file(self: &Rc<Self>, path: PathBuf) -> Result<(), String> {
        // Test hook: pick an enhancement level without the menu (M1 Anime4K acceptance).
        if let Ok(name) = std::env::var("NUVIO_GTK_TEST_ENHANCE") {
            self.video.borrow_mut().enhancement = nuvio_player::Enhancement::from_name(&name);
        }
        // Test hook: attach a local subtitle file, so "sync by ear" can be exercised before the
        // stream/subtitle pipeline of phase 3 exists.
        let mut test_subtitle = None;
        if let Some(path) = std::env::var_os("NUVIO_GTK_TEST_SUBTITLE").map(PathBuf::from) {
            match std::fs::read_to_string(&path) {
                Ok(text) => {
                    let url = path.to_string_lossy().into_owned();
                    let cues =
                        nuvio_core::autosync::parse_cues(text.trim_start_matches('\u{feff}'), &url);
                    eprintln!("[gtk4][diag] subtitle {} cues from {url}", cues.len());
                    *self.ear_target.borrow_mut() = Some(EarTarget {
                        cues,
                        url: Some(url.clone()),
                        language: None,
                    });
                    test_subtitle = Some(url);
                }
                Err(error) => eprintln!("[gtk4] subtitle {path:?}: {error}"),
            }
        } else {
            *self.ear_target.borrow_mut() = None;
        }
        // On Windows "file://F:\..." is not a valid URL; mpv accepts the local path directly.
        let url = if cfg!(windows) {
            path.to_string_lossy().into_owned()
        } else {
            format!("file://{}", path.display())
        };
        let request = LoadRequest {
            url,
            headers: Vec::new(),
            start_seconds: 0.0,
            paused: false,
            video: self.video.borrow().clone(),
            audio_url: None,
        };
        let title = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        self.open_player(request, title, None, test_subtitle, false)?;
        self.schedule_cycle(path);
        self.schedule_pip_test();
        // Test hook: run the automatic-at-load sync as if an addon subtitle had just loaded.
        if std::env::var_os("NUVIO_GTK_TEST_AUTOSYNC").is_some() {
            let state = self.clone();
            glib::timeout_add_seconds_local_once(3, move || state.maybe_auto_sync_reference());
        }

        if diag_enabled() {
            let widget = self.player_widget.clone();
            let session = self.session.clone();
            glib::timeout_add_seconds_local_once(2, move || {
                widget.probe_frame();
                if let Some(player) = session.borrow().as_ref() {
                    eprintln!(
                        "[gtk4][diag] glsl-shaders={:?} video-sync={:?} interpolation={:?} deband={:?}",
                        player.player().property("glsl-shaders"),
                        player.player().property("video-sync"),
                        player.player().property("interpolation"),
                        player.player().property("deband"),
                    );
                }
            });
        }
        if std::env::var_os("NUVIO_GTK_TEST_EAR_SYNC").is_some() {
            let state = self.clone();
            glib::timeout_add_seconds_local_once(3, move || state.start_or_cancel_ear_sync());
        }
        Ok(())
    }

    /// The page the content stack is showing right now, with the arguments needed to rebuild it.
    fn current_page(&self) -> Page {
        match self.content.visible_child_name().as_deref() {
            Some("details") => match self.details.open_args() {
                Some((content_type, id)) => Page::Details { content_type, id },
                None => Page::Route(NavRoute::Home),
            },
            Some("entity") => {
                let (kind, id, name) = self.entity.open_args();
                Page::Entity { kind, id, name }
            }
            Some("folder") => match self.folder.open_args() {
                Some((collection, folder)) => Page::Folder { collection, folder },
                None => Page::Route(NavRoute::Home),
            },
            Some("see_all") => {
                let (title, key) = self.see_all.open_args();
                Page::SeeAll { title, key }
            }
            Some("servers_browse") => {
                let (connection_id, name) = self.servers_browse.open_args();
                Page::ServersBrowse {
                    connection_id,
                    name,
                }
            }
            Some("livetv") => Page::Route(NavRoute::LiveTv),
            Some("search") => Page::Route(NavRoute::Search),
            Some("library") => Page::Route(NavRoute::Library),
            Some("settings") => Page::Route(NavRoute::Settings),
            _ => Page::Route(NavRoute::Home),
        }
    }

    fn push_history(&self) {
        let mut history = self.history.borrow_mut();
        if history.len() >= 40 {
            history.remove(0);
        }
        history.push(self.current_page());
    }

    /// Back button / Escape: the previous page, never straight to Home.
    fn go_back(self: &Rc<Self>) {
        let page = self.history.borrow_mut().pop();
        match page {
            Some(page) => self.restore_page(page),
            None => self.navigate(NavRoute::Home),
        }
    }

    fn restore_page(self: &Rc<Self>, page: Page) {
        match page {
            Page::Route(route) => self.navigate(route),
            Page::Details { content_type, id } => {
                self.content.set_visible_child_name("details");
                self.details.open(&content_type, &id);
            }
            Page::Entity { kind, id, name } => {
                self.content.set_visible_child_name("entity");
                self.entity.open(kind, id, name);
            }
            Page::Folder { collection, folder } => {
                self.content.set_visible_child_name("folder");
                self.folder.open(collection, folder);
            }
            Page::SeeAll { title, key } => {
                self.content.set_visible_child_name("see_all");
                self.see_all.open(&title, &key);
            }
            Page::ServersBrowse {
                connection_id,
                name,
            } => {
                self.content.set_visible_child_name("servers_browse");
                self.servers_browse.open(&connection_id, &name);
            }
        }
    }

    fn preview(&self, item: MetaPreview) {
        self.open_details(&item.content_type, &item.id);
    }

    fn continue_watching(&self, entry: ProgressEntry) {
        self.open_details(&entry.parent_meta_type, &entry.parent_meta_id);
    }

    fn open_see_all(self: &Rc<Self>, title: &str, key: &str) {
        self.push_history();
        self.content.set_visible_child_name("see_all");
        self.see_all.open(title, key);
    }

    fn open_servers_browse(self: &Rc<Self>, connection_id: &str, name: &str) {
        self.push_history();
        self.content.set_visible_child_name("servers_browse");
        self.servers_browse.open(connection_id, name);
    }

    /// Resolves a `srv1:` server card into a playable stream and plays it (the web
    /// `ServersPanel.play` flow; the token stays in Rust proxy headers).
    fn play_server_item(self: &Rc<Self>, connection_id: &str, preview: MetaPreview) {
        let item_id = preview
            .id
            .splitn(3, ':')
            .nth(2)
            .unwrap_or(preview.id.as_str())
            .to_string();
        let core = self.core.clone();
        let state = self.clone();
        let connection_id = connection_id.to_string();
        let core_async = core.clone();
        let connection_inner = connection_id.clone();
        run_blocking(
            "nuvio-server-stream",
            move || -> Result<String, String> {
                core.runtime.block_on(async move {
                    let core = &core_async;
                    let (item, descriptor) = nuvio_app::services::servers::stream_item(
                        &core.app_store,
                        core.active_profile(),
                        &connection_inner,
                        &item_id,
                    )
                    .await?;
                    let key = format!(
                        "server-{connection_inner}-{item_id}-{}",
                        nuvio_app::services::servers::random_id(8)
                    );
                    core.streams.remember(key.clone(), item);
                    nuvio_app::services::servers::begin_playback(descriptor);
                    Ok(key)
                })
            },
            move |result: Result<String, String>| match result {
                Ok(key) => {
                    let entry = StreamEntry {
                        key,
                        addon_name: connection_id.clone(),
                        name: Some(preview.name.clone()),
                        title: Some(preview.name.clone()),
                        description: None,
                        filename: None,
                        video_size: None,
                        kind: nuvio_app::streams::StreamKind::Direct,
                        debrid_playable: false,
                        debrid_provider: None,
                        header_names: Vec::new(),
                        not_web_ready: false,
                        external_url: None,
                        youtube_id: None,
                    };
                    let item = PlaybackItem {
                        content_type: preview.content_type.clone(),
                        parent_meta_id: preview.id.clone(),
                        parent_meta_type: preview.content_type.clone(),
                        video_id: preview.id.clone(),
                        title: preview.name.clone(),
                        logo: preview.logo.clone(),
                        poster: preview.poster.clone(),
                        background: preview.banner.clone(),
                        season_number: None,
                        episode_number: None,
                        episode_title: None,
                        episode_thumbnail: None,
                        release_info: preview.release_info.clone(),
                        provider_name: Some(connection_id.clone()),
                        last_stream_title: None,
                        original_title: None,
                    };
                    state.play_entry(entry, item);
                }
                Err(error) => state.alert(
                    &t("تعذّر تشغيل عنصر الخادم"),
                    &crate::gtk_ui::i18n::localize(&error),
                ),
            },
        );
    }

    fn open_folder(
        &self,
        collection: nuvio_app::services::collections::CollectionView,
        folder: nuvio_app::services::collections::FolderView,
    ) {
        self.push_history();
        self.content.set_visible_child_name("folder");
        self.folder.open(collection, folder);
    }

    fn open_entity(&self, kind: &str, id: i64, name: &str) {
        self.push_history();
        self.content.set_visible_child_name("entity");
        self.entity.open(kind.to_string(), id, name.to_string());
    }

    fn open_details(&self, content_type: &str, id: &str) {
        if content_type.trim().is_empty() || id.trim().is_empty() {
            return;
        }
        self.push_history();
        self.content.set_visible_child_name("details");
        self.details.open(content_type, id);
    }

    fn play_trailer(self: &Rc<Self>, trailer: MetaTrailer, content_title: String) {
        let request_id = self.trailer_request.get() + 1;
        self.trailer_request.set(request_id);
        *self.trailer_retry.borrow_mut() = Some((trailer.clone(), content_title.clone()));
        let kind = trailer.kind.trim();
        let header_type = if kind.is_empty() {
            t("تريلر")
        } else {
            kind.to_string()
        };
        let display_name = crate::gtk_ui::trailer_popup::trailer_display_name(&trailer);
        self.trailer_popup
            .open(&header_type, &display_name, &content_title);
        let direct = trailer.url.clone();
        let key = trailer.key.clone();
        let core = self.core.clone();
        let state = self.clone();
        run_blocking(
            "nuvio-trailer",
            move || -> Result<(String, Option<String>), String> {
                if let Some(url) = direct.filter(|url| !url.trim().is_empty()) {
                    return Ok((url, None));
                }
                let source = core.runtime.block_on(core.youtube.resolve(&key))?;
                Ok((source.video_url, source.audio_url))
            },
            move |result| {
                if state.trailer_request.get() != request_id {
                    return;
                }
                match result {
                    Ok((video_url, audio_url)) => {
                        let request = LoadRequest {
                            url: video_url,
                            headers: Vec::new(),
                            start_seconds: 0.0,
                            paused: false,
                            video: playback::video_config(&state.core, false),
                            audio_url,
                        };
                        if let Err(error) = state.trailer_popup.play(request) {
                            state
                                .trailer_popup
                                .show_error(&crate::gtk_ui::i18n::localize(&error));
                        }
                    }
                    Err(error) => state
                        .trailer_popup
                        .show_error(&crate::gtk_ui::i18n::localize(&error)),
                }
            },
        );
    }

    fn retry_trailer(self: &Rc<Self>) {
        let Some((trailer, content_title)) = self.trailer_retry.borrow().clone() else {
            return;
        };
        self.play_trailer(trailer, content_title);
    }

    fn on_trailer_closed(&self) {
        self.trailer_request.set(self.trailer_request.get() + 1);
        *self.trailer_retry.borrow_mut() = None;
    }

    fn close_trailer(&self) {
        if self.trailer_popup.is_open() {
            self.trailer_popup.close();
        } else {
            self.on_trailer_closed();
        }
    }

    fn play_channel(self: &Rc<Self>, channel: Channel) {
        if let Some(url) = channel.url.clone() {
            if let Err(error) = self.play_url(url, channel.name.clone()) {
                self.alert(
                    &t("تعذّر تشغيل القناة"),
                    &crate::gtk_ui::i18n::localize(&error),
                );
            }
            return;
        }
        self.play_item(PlaybackItem {
            content_type: channel.content_type.clone(),
            parent_meta_id: channel.meta_id.clone(),
            parent_meta_type: channel.content_type.clone(),
            video_id: channel.meta_id.clone(),
            title: channel.name.clone(),
            logo: channel.logo.clone(),
            poster: channel.logo.clone(),
            background: None,
            season_number: None,
            episode_number: None,
            episode_title: None,
            episode_thumbnail: None,
            release_info: None,
            provider_name: Some(channel.addon_name.clone()),
            last_stream_title: None,
            original_title: None,
        });
    }

    fn play_url(self: &Rc<Self>, url: String, title: String) -> Result<(), String> {
        let request = LoadRequest {
            url,
            headers: Vec::new(),
            start_seconds: 0.0,
            paused: false,
            video: playback::video_config(&self.core, false),
            audio_url: None,
        };
        self.open_player(request, title, None, None, false)
    }

    fn submit_intro_dialog(self: &Rc<Self>, position: f64) {
        let Some(item) = self.playing.borrow().clone() else {
            self.alert(&t("إرسال توقيت"), &t("لا يوجد عنوان قيد التشغيل."));
            return;
        };
        let duration = self
            .last
            .borrow()
            .lock()
            .ok()
            .map(|snapshot| snapshot.duration)
            .unwrap_or(0.0);
        let window = gtk4::Window::builder()
            .title(&t("إرسال توقيت إلى IntroDB"))
            .transient_for(&self.window)
            .modal(true)
            .default_width(420)
            .build();
        let root = GtkBox::new(Orientation::Vertical, 10);
        root.set_direction(crate::gtk_ui::i18n::text_direction());
        root.set_margin_top(16);
        root.set_margin_bottom(16);
        root.set_margin_start(16);
        root.set_margin_end(16);
        let kind_names = [t("مقدمة"), t("موجز"), t("نهاية")];
        let kind_refs: Vec<&str> = kind_names.iter().map(|s| s.as_str()).collect();
        let kinds = DropDown::from_strings(&kind_refs);
        let start = Entry::new();
        start.set_text(&format_clock(position));
        let end = Entry::new();
        let end_seconds = if duration > position + 5.0 {
            (position + 90.0).min(duration)
        } else {
            position + 90.0
        };
        end.set_text(&format_clock(end_seconds));
        let submit = Button::with_label(&t("إرسال"));
        submit.add_css_class("primary");
        let status = Label::new(None);
        status.add_css_class("muted");
        status.set_wrap(true);
        status.set_xalign(crate::gtk_ui::i18n::start_align());
        status.set_halign(gtk4::Align::Fill);
        root.append(&kinds);
        root.append(&start);
        root.append(&end);
        root.append(&submit);
        root.append(&status);
        window.set_child(Some(&root));
        {
            let core = self.core.clone();
            let window = window.clone();
            let status = status.clone();
            let start = start.clone();
            let end = end.clone();
            let item = item.clone();
            submit.connect_clicked(move |_| {
                let Some(from) = parse_clock(&start.text()) else {
                    status.set_text(&t("وقت البداية غير صالح (MM:SS)."));
                    return;
                };
                let Some(to) = parse_clock(&end.text()) else {
                    status.set_text(&t("وقت النهاية غير صالح (MM:SS)."));
                    return;
                };
                if to <= from {
                    status.set_text(&t("النهاية يجب أن تكون بعد البداية."));
                    return;
                }
                let kind = ["intro", "recap", "outro"][kinds.selected() as usize].to_string();
                let imdb = item
                    .parent_meta_id
                    .strip_prefix("tt")
                    .map(|_| item.parent_meta_id.clone())
                    .or_else(|| {
                        item.video_id
                            .split(':')
                            .find(|part| part.starts_with("tt"))
                            .map(str::to_string)
                    });
                let Some(imdb) = imdb else {
                    status.set_text(&t("لا يوجد معرّف IMDb لهذا العنوان."));
                    return;
                };
                let key = core.app_store.provider_credentials().ok().and_then(|all| {
                    all.get(&core.active_profile())
                        .and_then(|profile| profile.get("introdb").cloned())
                });
                let Some(key) = key.filter(|key| !key.trim().is_empty()) else {
                    status.set_text(&t("أضف مفتاح IntroDB من إعدادات الحساب/التشغيل أولاً."));
                    return;
                };
                let season = item.season_number.unwrap_or(1) as i64;
                let episode = item.episode_number.unwrap_or(1) as i64;
                status.set_text(&t("جارٍ الإرسال…"));
                let status_done = status.clone();
                let window_done = window.clone();
                let core_work = core.clone();
                run_blocking(
                    "nuvio-introdb",
                    move || {
                        core_work
                            .runtime
                            .block_on(nuvio_app::services::segments::submit_intro(
                                &key, &imdb, season, episode, &kind, from, to,
                            ))
                    },
                    move |result| match result {
                        Ok(true) => {
                            status_done.set_text(&t("تم الإرسال إلى IntroDB."));
                            window_done.close();
                        }
                        Ok(false) => status_done.set_text(&t("رفضت IntroDB التوقيت.")),
                        Err(error) => status_done.set_text(&crate::gtk_ui::i18n::t_fmt(
                            "تعذّر الإرسال: {}",
                            &[format!("{}", error)],
                        )),
                    },
                );
            });
        }
        window.present();
    }

    fn reopen_sources(self: &Rc<Self>) {
        if let Some(item) = self.playing.borrow().clone() {
            self.play_item(item);
        }
    }

    /// Asks the subtitle addons of this profile for subtitles of the current video. Runs off the
    /// GTK thread; the menu keeps working while the request is in flight.
    fn search_subtitles(self: &Rc<Self>) {
        if self.subtitle_searching.get() {
            return;
        }
        let Some(video) = self.subtitle_video.borrow().clone() else {
            return;
        };
        self.subtitle_searching.set(true);
        self.player_widget
            .set_subtitle_search_status(&t("جارٍ البحث عن الترجمات في الإضافات…"));
        let core = self.core.clone();
        let session = self.subtitle_session.get();
        let widget = self.player_widget.clone();
        let state = self.clone();
        run_blocking(
            "nuvio-subtitle-search",
            move || {
                core.runtime.block_on(async {
                    let loaded = core.addons.loaded().await?;
                    Ok::<_, String>(
                        nuvio_app::services::subtitles::search(
                            &core.addons.client,
                            &loaded.manifests,
                            &video,
                        )
                        .await,
                    )
                })
            },
            move |result: Result<
                (
                    Vec<nuvio_app::services::subtitles::Found>,
                    nuvio_app::services::subtitles::SubtitleList,
                ),
                String,
            >| {
                state.subtitle_searching.set(false);
                if session != state.subtitle_session.get() {
                    return;
                }
                match result {
                    Ok((found, list)) => {
                        *state.subtitle_found.borrow_mut() = found;
                        let choices: Vec<SubtitleChoice> = list
                            .options
                            .iter()
                            .map(|option| SubtitleChoice {
                                label: option.title.clone(),
                                detail: if option.source == "Fonte" {
                                    t("من المصدر")
                                } else {
                                    t("من الإضافة")
                                },
                                language: option.language.clone(),
                                target: SubtitleTarget::Addon(option.index),
                            })
                            .collect();
                        widget.set_subtitle_choices(choices);
                        let status = if list.addons == 0 {
                            t("لا توجد إضافات ترجمة مفعّلة.")
                        } else if list.options.is_empty() {
                            t("لم يتم العثور على ترجمات لهذا الفيديو.")
                        } else {
                            String::new()
                        };
                        widget.set_subtitle_search_status(&status);
                    }
                    Err(error) => widget.set_subtitle_search_status(&crate::gtk_ui::i18n::t_fmt(
                        "تعذّر البحث عن الترجمات: {}",
                        &[format!("{}", error)],
                    )),
                }
            },
        );
    }

    /// Downloads an addon subtitle and adds it to the playing session as an mpv track.
    fn load_subtitle(self: &Rc<Self>, index: usize) {
        let Some(chosen) = self.subtitle_found.borrow().get(index).cloned() else {
            self.player_widget
                .set_subtitle_search_status(&t("تعذّر العثور على هذه الترجمة."));
            return;
        };
        let session = self.subtitle_session.get();
        let core = self.core.clone();
        let name = format!("{session}-{index}");
        let url = chosen.url.clone();
        let title = chosen.title.clone();
        let language = nuvio_app::services::playback::normalize_language(&chosen.language);
        let widget = self.player_widget.clone();
        let state = self.clone();
        let cue_source = url.clone();
        run_blocking(
            "nuvio-subtitle-load",
            move || {
                core.runtime
                    .block_on(nuvio_app::services::subtitles::download(
                        &core.addons.client,
                        &url,
                        &name,
                    ))
                    .map(|file| {
                        // The cues the "sync by ear" button listens against (parsed off-thread).
                        let cues = std::fs::read(&file)
                            .map(|bytes| {
                                nuvio_core::autosync::parse_cues(
                                    &String::from_utf8_lossy(&bytes),
                                    &url,
                                )
                            })
                            .unwrap_or_default();
                        (file, cues)
                    })
            },
            move |result: Result<(std::path::PathBuf, Vec<SyncCue>), String>| match result {
                Ok((file, cues)) => {
                    if session != state.subtitle_session.get() {
                        return;
                    }
                    if let Some(player) = state.session.borrow().as_ref() {
                        if player.player().snapshot().session == session {
                            player.send(PlayerCommand::AddSubtitle {
                                url: file.to_string_lossy().into_owned(),
                                title: Some(title),
                                lang: language.clone(),
                            });
                            player.send(PlayerCommand::SetSubtitleVisible { visible: true });
                            *state.active_sync.lock().expect("active sync lock") = None;
                            *state.check_ahead.lock().expect("check-ahead lock") = None;
                            let _ = state.live_follow.borrow_mut().take();
                            *state.before_sync.borrow_mut() = None;
                            player.send(PlayerCommand::SetSecondarySubtitle { id: None });
                            *state.ear_target.borrow_mut() = Some(EarTarget {
                                cues,
                                url: Some(cue_source),
                                language,
                            });
                            state.maybe_auto_sync_reference();
                            return;
                        }
                    }
                    widget.set_subtitle_search_status(&t("انتهت جلسة التشغيل."));
                }
                Err(error) => widget.set_subtitle_search_status(&crate::gtk_ui::i18n::t_fmt(
                    "تعذّر تحميل الترجمة: {}",
                    &[format!("{}", error)],
                )),
            },
        );
    }

    /// Applies a look change from the subtitle menu to mpv and saves it to the profile.
    fn change_subtitle_settings(&self, settings: nuvio_store::settings::SubtitleSettings) {
        let Ok(profile) = self
            .core
            .app_store
            .profile_settings(self.core.active_profile())
        else {
            return;
        };
        let mut player_settings = profile.player;
        player_settings.subtitle = settings.clone();
        let font = nuvio_app::services::fonts::mpv_font(&self.core.app_store, &settings.font_id);
        let style = nuvio_app::services::playback::subtitle_style(&player_settings, font);
        if let Some(player) = self.session.borrow().as_ref() {
            player.send(PlayerCommand::ApplySubtitleStyle { style });
        }
        let _ = self
            .core
            .app_store
            .update_profile_settings(self.core.active_profile(), |s| {
                s.player.subtitle = settings;
            });
    }

    fn release_year(value: &str) -> Option<i32> {
        value
            .split(|c: char| !c.is_ascii_digit())
            .find(|part| part.len() == 4)
            .and_then(|part| part.parse::<i32>().ok())
            .filter(|year| (1900..=2039).contains(year))
    }

    fn play_item(self: &Rc<Self>, item: PlaybackItem) {
        let title = match (item.season_number, item.episode_number) {
            (Some(season), Some(episode)) => format!(
                "{} — S{season:02}E{episode:02}",
                item.episode_title
                    .clone()
                    .unwrap_or_else(|| item.title.clone())
            ),
            _ => item.title.clone(),
        };
        let state = self.clone();
        let picked = item.clone();
        let on_pick: Rc<dyn Fn(StreamEntry)> = Rc::new(move |entry| {
            state.play_entry(entry, picked.clone());
        });
        let state = self.clone();
        let picked = item.clone();
        let on_download: Rc<dyn Fn(StreamEntry)> = Rc::new(move |entry| {
            state.download_entry(entry, picked.clone());
        });
        let dialog = StreamsDialog::new(
            &self.window,
            self.core.clone(),
            &title,
            on_pick,
            on_download,
        );
        let year = item.release_info.as_deref().and_then(Self::release_year);
        dialog.search(
            item.content_type.clone(),
            item.video_id.clone(),
            item.title.clone(),
            item.original_title.clone(),
            year,
            item.season_number,
            item.episode_number,
        );
    }

    fn play_entry(self: &Rc<Self>, entry: StreamEntry, item: PlaybackItem) {
        let core = self.core.clone();
        let state = self.clone();
        let entry_store = entry.clone();
        run_blocking(
            "nuvio-resolve",
            move || {
                core.runtime
                    .block_on(playback::resolve_stream(&core, &entry.key))
            },
            move |result| match result {
                Ok((source, stream)) => {
                    let torrent = source.torrent;
                    *state.playing_entry.borrow_mut() = Some(entry_store);
                    *state.playing_audio_url.borrow_mut() = source.audio_url.clone();
                    let mut item = item;
                    playback::remember_provider(&mut item, &stream);
                    let title = item.title.clone();
                    let request = LoadRequest {
                        url: source.url,
                        headers: source.headers,
                        start_seconds: 0.0,
                        paused: false,
                        video: playback::video_config(&state.core, true),
                        audio_url: source.audio_url,
                    };
                    if let Err(error) = state.open_player(request, title, Some(item), None, torrent)
                    {
                        state.alert(&t("تعذّر التشغيل"), &crate::gtk_ui::i18n::localize(&error));
                    }
                }
                Err(error) if error == nuvio_app::p2p::NEEDS_CONSENT => state.alert(
                    &t("تفعيل التورنت"),
                    &t("فعّل «التورنت (P2P)» من الإعدادات ← التشغيل ثم أعد المحاولة."),
                ),
                Err(error) => {
                    state.alert(&t("تعذّر حل المصدر"), &crate::gtk_ui::i18n::localize(&error))
                }
            },
        );
    }

    /// Queues a stream for download (the desktop `download_from_stream` port): the same
    /// logical content is replaced, files removed, headers kept in Rust. Every kind that
    /// resolves to one file works: direct and debrid-resolved links download over HTTP,
    /// pure torrents (Knaben's TB rows) through the P2P engine from their magnet, and
    /// Usenet/Easynews through their local relays.
    fn download_entry(self: &Rc<Self>, entry: StreamEntry, item: PlaybackItem) {
        use nuvio_app::services::downloads;
        let core = self.core.clone();
        let state = self.clone();
        run_blocking(
            "nuvio-download",
            move || -> Result<String, String> {
                let (source, stream) = core
                    .runtime
                    .block_on(playback::resolve_stream(&core, &entry.key))?;
                let url = if source.torrent {
                    nuvio_app::p2p::magnet_for(&stream)?
                } else if nuvio_core::downloads::is_supported_download_url(&source.url) {
                    source.url.clone()
                } else {
                    return Err(t("هذا المصدر لا يمكن تنزيله"));
                };
                let profile = core.active_profile();
                let existing = core
                    .app_store
                    .downloads(profile)
                    .map_err(|error| error.to_string())?;
                let download =
                    downloads::item_from_stream(profile, &stream, &url, &item, &existing);
                let dir = downloads::chosen_folder(&core.app_store);
                let _ = std::fs::create_dir_all(&dir);
                let mut saved: Vec<_> = existing
                    .iter()
                    .filter(|old| old.logical_content_key() != download.logical_content_key())
                    .cloned()
                    .collect();
                for old in existing
                    .iter()
                    .filter(|old| old.logical_content_key() == download.logical_content_key())
                {
                    core.downloads.cancel(&old.id);
                    downloads::remove_files(&dir, &old.file_name);
                }
                saved.push(download.clone());
                core.app_store
                    .set_downloads(profile, saved)
                    .map_err(|error| error.to_string())?;
                // Torrent downloads serve the file from the local engine: no addon headers.
                if !url.starts_with("magnet:") {
                    core.downloads
                        .set_headers(&download.id, stream.playback_request_headers());
                }
                core.downloads.start(
                    core.app_store.clone(),
                    profile,
                    download.id.clone(),
                    download.source_url.clone(),
                    dir,
                    Some(core.clone()),
                );
                Ok(download.title)
            },
            move |result: Result<String, String>| match result {
                Ok(title) => state.alert(&t("بدأ التنزيل"), &title),
                Err(error) if error == nuvio_app::p2p::NEEDS_CONSENT => state.alert(
                    &t("تفعيل التورنت"),
                    &t("فعّل «التورنت (P2P)» من الإعدادات ← التشغيل ثم أعد المحاولة."),
                ),
                Err(error) => {
                    state.alert(&t("تعذّر التنزيل"), &crate::gtk_ui::i18n::localize(&error))
                }
            },
        );
    }

    fn alert(&self, title: &str, message: &str) {
        let dialog = gtk4::AlertDialog::builder()
            .modal(true)
            .message(title)
            .detail(message)
            .build();
        dialog.show(Some(&self.window));
    }

    fn resume_seconds(&self, item: &PlaybackItem) -> f64 {
        let profile = self.core.active_profile();
        self.core
            .app_store
            .progress(profile)
            .ok()
            .and_then(|entries| {
                entries
                    .into_iter()
                    .find(|entry| entry.video_id == item.video_id && !entry.is_completed)
            })
            .map(|entry| entry.last_position_ms as f64 / 1000.0)
            .filter(|seconds| *seconds > 5.0)
            .unwrap_or(0.0)
    }

    fn open_player(
        self: &Rc<Self>,
        mut request: LoadRequest,
        title: String,
        progress: Option<PlaybackItem>,
        test_subtitle: Option<String>,
        torrent: bool,
    ) -> Result<(), String> {
        self.close_player();
        self.playing_torrent.store(torrent, Ordering::Relaxed);
        if let Some(item) = &progress {
            if request.start_seconds <= 0.0 {
                request.start_seconds = self.resume_seconds(item);
            }
        }
        let (api, lib) = self.core.ensure_mpv_api()?;
        let session_id = self.core.next_session();
        *self.headers.borrow_mut() = request.headers.clone();
        *self.video_url.borrow_mut() = Some(request.url.clone());

        let (tx, rx) = std::sync::mpsc::channel::<PlayerSnapshot>();
        let last = Arc::new(Mutex::new(request_snapshot(session_id)));
        *self.last.borrow_mut() = last.clone();
        let diag = diag_enabled();
        let last_log = Arc::new(std::sync::Mutex::new(f64::NEG_INFINITY));
        let last_error = Arc::new(std::sync::Mutex::new(None::<String>));
        let tracker = self.core.clone();
        let active_sync_tick = self.active_sync.clone();
        let sync_player_tick = self.sync_player.clone();
        let check_tick = self.check_ahead.clone();
        let torrent_tick = self.playing_torrent.clone();
        let engine_cache_tick = self.whisper_engine.clone();
        let video_url_tick = request.url.clone();
        let headers_tick = request.headers.clone();
        let sink: SnapshotSink = Arc::new(move |snapshot: &PlayerSnapshot| {
            if diag {
                let should_log = {
                    let mut last = last_log.lock().expect("diag log lock");
                    if (*last < 0.0 && snapshot.loaded) || snapshot.time_pos - *last >= 1.0 {
                        *last = snapshot.time_pos;
                        true
                    } else {
                        false
                    }
                };
                let new_error = snapshot.error.as_ref().is_some_and(|error| {
                    let mut last = last_error.lock().expect("diag error lock");
                    if last.as_deref() == Some(error.as_str()) {
                        false
                    } else {
                        *last = Some(error.clone());
                        true
                    }
                });
                if should_log || new_error {
                    eprintln!(
                        "[gtk4][diag] t={:.2}/{:.2} paused={} buffering={} hwdec={:?} codec={:?} {}x{} fps={:.2} dropped={} error={:?}",
                        snapshot.time_pos,
                        snapshot.duration,
                        snapshot.paused,
                        snapshot.buffering,
                        snapshot.hwdec_current,
                        snapshot.video_codec,
                        snapshot.width,
                        snapshot.height,
                        snapshot.fps,
                        snapshot.dropped_frames,
                        snapshot.error,
                    );
                }
            }
            if let Ok(mut last) = last.lock() {
                *last = snapshot.clone();
            }
            tracker.progress.observe(snapshot);
            {
                // Server playback reporting (START/PAUSE/PROGRESS) spawns on the runtime.
                let _entered = tracker.runtime.enter();
                nuvio_app::services::servers::observe_snapshot(
                    snapshot.loaded,
                    snapshot.paused,
                    snapshot.buffering,
                    snapshot.ended,
                    snapshot.time_pos,
                    snapshot.duration,
                );
            }
            let _ = tx.send(snapshot.clone());
            // Follow a multi-part sync map: keep the subtitle delay at the map's for this
            // position. This runs on mpv's event thread under the player crate's snapshot
            // lock, so it only reads the snapshot it was handed and executes on the core
            // directly (never `Player::snapshot()`).
            if snapshot.session == session_id {
                if snapshot.buffering {
                    if let Ok(guard) = check_tick.lock() {
                        if let Some(check) = guard.as_ref() {
                            check.cancel.store(true, Ordering::Relaxed);
                        }
                    }
                }
                if let Ok(player) = sync_player_tick.lock().map(|slot| slot.clone()) {
                    if let Some(player) = player {
                        // A check-ahead result a worker thread computed.
                        let pending_outcome = {
                            let mut guard = check_tick.lock().ok();
                            guard
                                .as_mut()
                                .and_then(|slot| slot.as_mut())
                                .and_then(|check| check.pending.take())
                        };
                        if let Some(outcome) = pending_outcome {
                            let now_tick = std::time::Instant::now();
                            match outcome {
                                CheckOutcome::Agree(end) => {
                                    if let Ok(mut guard) = check_tick.lock() {
                                        if let Some(check) = guard.as_mut() {
                                            check.ahead.on_agree(end, now_tick);
                                        }
                                    }
                                }
                                CheckOutcome::Unclear => {
                                    if let Ok(mut guard) = check_tick.lock() {
                                        if let Some(check) = guard.as_mut() {
                                            check.ahead.on_unclear(now_tick);
                                        }
                                    }
                                }
                                CheckOutcome::GaveWay => {
                                    if let Ok(mut guard) = check_tick.lock() {
                                        *guard = None;
                                    }
                                }
                                CheckOutcome::Mismatch(local, heard_start, heard_end) => {
                                    let map_now = active_sync_tick.lock().ok().and_then(|guard| {
                                        guard.as_ref().map(|active| active.map().clone())
                                    });
                                    if let Some(map_now) = map_now {
                                        let new_map =
                                            check_tick.lock().ok().and_then(|mut guard| {
                                                guard.as_mut().and_then(|check| {
                                                    check.ahead.on_mismatch(
                                                        local,
                                                        heard_start,
                                                        heard_end,
                                                        &map_now,
                                                        now_tick,
                                                    )
                                                })
                                            });
                                        if let Some(new_map) = new_map {
                                            let by_now = check_tick
                                                .lock()
                                                .ok()
                                                .and_then(|guard| {
                                                    guard.as_ref().map(|check| check.by.clone())
                                                })
                                                .unwrap_or_default();
                                            let old_key =
                                                active_sync_tick.lock().ok().and_then(|guard| {
                                                    guard.as_ref().and_then(|active| {
                                                        active.key().map(str::to_owned)
                                                    })
                                                });
                                            let delay_ms = ((new_map.delay_at(snapshot.time_pos)
                                                * 1000.0)
                                                .round()
                                                as i64)
                                                .clamp(-60_000, 60_000);
                                            let _ =
                                                player.execute(&PlayerCommand::SetSubtitleSpeed {
                                                    speed: 1.0,
                                                });
                                            let _ =
                                                player.execute(&PlayerCommand::SetSubtitleDelay {
                                                    ms: delay_ms,
                                                });
                                            if let Ok(mut guard) = active_sync_tick.lock() {
                                                *guard = Some(
                                                    nuvio_core::sync_memory::ActiveSyncMap::new(
                                                        new_map.clone(),
                                                        snapshot.sid.clone(),
                                                        old_key.clone(),
                                                        delay_ms,
                                                    ),
                                                );
                                            }
                                            if let Some(key) = &old_key {
                                                let _ = tracker.app_store.remember_subtitle_sync(
                                                    key.clone(),
                                                    new_map.clone(),
                                                    &by_now,
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        let (mut apply_ms, mut manual_key) = (None, None);
                        if let Ok(mut guard) = active_sync_tick.lock() {
                            if let Some(active) = guard.as_mut() {
                                match active.tick(
                                    snapshot.time_pos,
                                    snapshot.sub_delay_ms,
                                    snapshot.sub_speed,
                                    snapshot.sid.as_deref(),
                                ) {
                                    nuvio_core::sync_memory::SyncTick::Apply(ms) => {
                                        apply_ms = Some(ms)
                                    }
                                    nuvio_core::sync_memory::SyncTick::ManualOverride => {
                                        manual_key = active.key().map(str::to_owned);
                                        *guard = None;
                                        if diag {
                                            eprintln!(
                                                "[gtk4][autosync] manual override: followed map dropped, viewer's timing kept"
                                            );
                                        }
                                    }
                                    nuvio_core::sync_memory::SyncTick::TrackChanged => {
                                        *guard = None
                                    }
                                    nuvio_core::sync_memory::SyncTick::Keep => {}
                                }
                            }
                        }
                        if let Some(ms) = apply_ms {
                            let _ = player.execute(&PlayerCommand::SetSubtitleDelay { ms });
                        } else if let Some(key) = manual_key {
                            if let Ok(mut check) = check_tick.lock() {
                                *check = None;
                            }
                            let _ = tracker.app_store.forget_subtitle_sync(&key);
                        }
                    }
                }
                // Check the followed map ahead when one is due (a worker hears the stretch;
                // its result is applied above on a later tick).
                if !snapshot.buffering
                    && !snapshot.paused
                    && snapshot.loaded
                    && snapshot.duration > 0.0
                    && !torrent_tick.load(Ordering::Relaxed)
                {
                    let now_tick = std::time::Instant::now();
                    let spawn = match check_tick.lock() {
                        Ok(mut guard) => match guard.as_mut() {
                            None => None,
                            Some(check) => {
                                if check.running || !check.ahead.due(now_tick) {
                                    None
                                } else {
                                    let map = active_sync_tick.lock().ok().and_then(|active| {
                                        active.as_ref().map(|active| active.map().clone())
                                    });
                                    match map {
                                        Some(map) => match check_at_sync(
                                            &map,
                                            &check.cues,
                                            snapshot.time_pos,
                                            snapshot.duration,
                                        ) {
                                            Some(at) => {
                                                check.running = true;
                                                check.cancel.store(false, Ordering::Relaxed);
                                                Some((
                                                    check.cues.clone(),
                                                    map,
                                                    at,
                                                    check.cancel.clone(),
                                                ))
                                            }
                                            None => {
                                                check.ahead.reschedule(now_tick, 5);
                                                None
                                            }
                                        },
                                        None => None,
                                    }
                                }
                            }
                        },
                        Err(_) => None,
                    };
                    if let Some((cues, map, at, cancel)) = spawn {
                        let model_path = if tracker.app_store.subtitle_sync_ai().unwrap_or(false) {
                            let model = nuvio_app::whisper::WhisperModel::for_device();
                            nuvio_app::whisper::find_model(
                                &nuvio_app::whisper::model_dir(&tracker.app_store.dir()),
                                model,
                            )
                        } else {
                            None
                        };
                        let check_worker = check_tick.clone();
                        let engine_worker = engine_cache_tick.clone();
                        let url_worker = video_url_tick.clone();
                        let headers_worker = headers_tick.clone();
                        std::thread::spawn(move || {
                            run_check_worker(
                                check_worker,
                                engine_worker,
                                url_worker,
                                headers_worker,
                                cues,
                                map,
                                at,
                                model_path,
                                cancel,
                            )
                        });
                    }
                }
            }
        });

        let player = PlayerSession::open(api, session_id, &request, sink)?;
        let handle = player.player().raw_mpv_handle();
        *self.attach_info.borrow_mut() = Some((lib.clone(), handle));
        if torrent {
            self.core.p2p_session.store(session_id, Ordering::SeqCst);
            let core = self.core.clone();
            let widget = self.player_widget.clone();
            glib::timeout_add_seconds_local(1, move || {
                if !core.p2p.is_active() {
                    widget.set_p2p_status(None);
                    return glib::ControlFlow::Break;
                }
                let status = core.p2p.refresh();
                widget.set_p2p_status(Some(crate::gtk_ui::i18n::t_fmt(
                    "P2P: {} · أقران {} · ↓ {} KB/s · {}%",
                    &[
                        format!("{}", status.state),
                        format!("{}", status.peers),
                        format!("{:.0}", status.download_speed as f64 / 1024.0),
                        format!("{:.1}", status.total_progress * 100.0),
                    ],
                )));
                glib::ControlFlow::Continue
            });
        }
        if diag_enabled() {
            eprintln!(
                "[gtk4][diag] session {session_id} opened: fds={} rss={}MB",
                process_fd_count(),
                process_rss_mb()
            );
        }

        if let Some(id) = self.live_poll_source.borrow_mut().take() {
            id.remove();
        }
        {
            let state_poll = self.clone();
            let source = glib::timeout_add_local(Duration::from_millis(500), move || {
                state_poll.live_follow_poll();
                glib::ControlFlow::Continue
            });
            *self.live_poll_source.borrow_mut() = Some(source);
        }
        self.player_widget.set_title(&title);
        self.player_widget.push_snapshots(rx);
        let player_arc = player.player().clone();
        if let Ok(mut slot) = self.sync_player.lock() {
            *slot = Some(player_arc.clone());
        }
        *self.session.borrow_mut() = Some(player);
        *self.playing.borrow_mut() = progress.clone();

        // Subtitle menu context: the addons need to know which video to search for.
        self.subtitle_session.set(session_id);
        self.subtitle_searching.set(false);
        *self.subtitle_found.borrow_mut() = Vec::new();
        *self.subtitle_video.borrow_mut() = Some(nuvio_app::services::subtitles::Video {
            content_type: progress
                .as_ref()
                .map(|item| item.content_type.clone())
                .unwrap_or_else(|| "movie".into()),
            id: progress
                .as_ref()
                .map(|item| item.video_id.clone())
                .unwrap_or_default(),
            hash: None,
            size: None,
            filename: nuvio_app::services::subtitles::filename_from_url(&request.url),
            own: Vec::new(),
        });
        self.player_widget.clear_subtitle_menu();

        // The profile's player settings (subtitle style, languages, resize, buffer) and the
        // automatic track choice once the tracks are known.
        let settings = self
            .core
            .app_store
            .profile_settings(self.core.active_profile())
            .map(|settings| settings.player)
            .unwrap_or_default();
        let device = nuvio_app::services::playback::device_languages();
        let audio = nuvio_app::services::playback::audio_targets(&settings, &device);
        let subtitles = nuvio_app::services::playback::subtitle_targets(&settings, &device);
        self.player_widget
            .set_subtitle_settings(settings.subtitle.clone());
        let mut preferred: Vec<String> = [
            settings.preferred_subtitle_language.clone(),
            settings
                .secondary_preferred_subtitle_language
                .clone()
                .unwrap_or_default(),
        ]
        .into_iter()
        .filter(|language| !language.is_empty())
        .collect();
        preferred.extend(device.iter().cloned());
        self.player_widget.set_preferred_languages(preferred);
        let font =
            nuvio_app::services::fonts::mpv_font(&self.core.app_store, &settings.subtitle.font_id);
        if let Some(player) = self.session.borrow().as_ref() {
            for command in nuvio_app::services::playback::startup_commands(&settings, &audio, font)
            {
                player.send(command);
            }
        }
        {
            let snapshot_player = player_arc.clone();
            let command_player = player_arc.clone();
            let audio = audio.clone();
            let subtitles = subtitles.clone();
            std::thread::Builder::new()
                .name("nuvio-tracks".into())
                .spawn(move || {
                    nuvio_app::services::playback::select_tracks_when_loaded(
                        || Some(snapshot_player.snapshot()),
                        move |command| {
                            let _ = command_player.execute(&command);
                        },
                        session_id,
                        audio,
                        subtitles,
                        Duration::from_secs(20),
                    );
                })
                .ok();
        }
        let auto_kinds: Vec<nuvio_core::skip::Kind> = settings
            .auto_skip_segments
            .iter()
            .filter_map(|kind| match kind.as_str() {
                "intro" => Some(nuvio_core::skip::Kind::Intro),
                "recap" => Some(nuvio_core::skip::Kind::Recap),
                "outro" => Some(nuvio_core::skip::Kind::Outro),
                "movie-credits" => Some(nuvio_core::skip::Kind::MovieCredits),
                _ => None,
            })
            .collect();
        self.player_widget.set_auto_skip(auto_kinds);
        if let Some(item) = progress {
            let skip_item = item.clone();
            let next_item = item.clone();
            playback::start_progress(&self.core, session_id, item);
            let core = self.core.clone();
            let widget = self.player_widget.clone();
            run_blocking(
                "nuvio-skip",
                move || {
                    core.runtime
                        .block_on(playback::skip_segments_for(&core, &skip_item))
                },
                move |segments| widget.set_skip_segments(segments),
            );
            let next_core = self.core.clone();
            let next_widget = self.player_widget.clone();
            let next_state = self.clone();
            let autoplay = self
                .core
                .app_store
                .profile_settings(self.core.active_profile())
                .map(|settings| settings.player.auto_play_next_episode_enabled)
                .unwrap_or(false);
            run_blocking(
                "nuvio-next-episode",
                move || {
                    next_core
                        .runtime
                        .block_on(playback::next_episode(&next_core, &next_item))
                },
                move |next| {
                    if let Some((next, label)) = next {
                        let state = next_state.clone();
                        let target = next.clone();
                        next_widget.set_next_episode(
                            Some(label),
                            Some(Rc::new(move || state.play_item(target.clone()))),
                            autoplay,
                        );
                    }
                },
            );
        }
        self.root.set_visible_child_name("player");
        self.player_widget.root.grab_focus();
        // Fetch once in the background; opening the menu later asks again only when needed.
        self.search_subtitles();

        let session = self.session.clone();
        self.player_widget.attach_mpv(lib, handle, move || {
            if let Some(player) = session.borrow().as_ref() {
                player.load(request);
                if let Some(url) = test_subtitle {
                    // loadfile is async: sub-add right away fails ("error running
                    // command") while mpv is still loading the file. Attach shortly after.
                    let session = session.clone();
                    glib::timeout_add_local_once(
                        std::time::Duration::from_millis(900),
                        move || {
                            if let Some(player) = session.borrow().as_ref() {
                                player.send(PlayerCommand::AddSubtitle {
                                    url,
                                    title: Some(t("اختبار")),
                                    lang: Some("ara".into()),
                                });
                                player.send(PlayerCommand::SetSubtitleVisible { visible: true });
                            }
                        },
                    );
                }
            }
        });
        Ok(())
    }

    /// After an addon subtitle loads: time it against the video when the profile asks for
    /// automatic sync (the desktop does the same on a preferred subtitle).
    fn maybe_auto_sync_reference(self: &Rc<Self>) {
        let enabled = self
            .core
            .app_store
            .profile_settings(self.core.active_profile())
            .map(|settings| settings.player.subtitle.auto_sync_enabled)
            .unwrap_or(false);
        if enabled {
            self.start_reference_sync(false);
        }
    }

    /// Puts a sync map on the playing file: a single-part map is a constant speed + delay;
    /// a multi-part map is followed dynamically by the snapshot sink (speed 1, delay kept at
    /// `map.delay_at(position)`). The timing is remembered for this video and file.
    fn activate_sync_map(
        &self,
        map: &nuvio_core::sync_memory::SyncMap,
        by: &str,
        key: Option<String>,
        follow: bool,
        places: usize,
    ) {
        let (now, sid, sub_delay, sub_speed) = {
            let last = self.last.borrow();
            match last.lock() {
                Ok(snapshot) => (
                    snapshot.time_pos,
                    snapshot.sid.clone(),
                    snapshot.sub_delay_ms,
                    snapshot.sub_speed,
                ),
                Err(_) => (0.0, None, 0, 1.0),
            }
        };
        if let Some(key) = &key {
            let _ = self
                .core
                .app_store
                .remember_subtitle_sync(key.clone(), map.clone(), by);
        }
        {
            let mut slot = self.before_sync.borrow_mut();
            if slot.is_none() {
                *slot = Some((sub_delay, sub_speed, key.clone()));
            }
        }
        let session_ref = self.session.borrow();
        let Some(player) = session_ref.as_ref() else {
            return;
        };
        let listened = follow && by != "the video's own subtitles";
        if !follow {
            if let Some((speed, shift)) = map.as_single() {
                if let Ok(mut active) = self.active_sync.lock() {
                    *active = None;
                }
                if let Ok(mut check) = self.check_ahead.lock() {
                    *check = None;
                }
                let delay = ((shift * 1000.0).round() as i64).clamp(-60_000, 60_000);
                player.send(PlayerCommand::SetSubtitleSpeed { speed });
                player.send(PlayerCommand::SetSubtitleDelay { ms: delay });
                let status = if (speed - 1.0).abs() > 0.0005 {
                    crate::gtk_ui::i18n::t_fmt(
                        "تم الضبط مع ترجمة الفيديو: {} ms بسرعة {}",
                        &[format!("{:+}", delay), format!("{:.4}", speed)],
                    )
                } else {
                    crate::gtk_ui::i18n::t_fmt(
                        "تم الضبط مع ترجمة الفيديو: {} ms",
                        &[format!("{:+}", delay)],
                    )
                };
                self.player_widget.set_sync_status(&status);
                return;
            }
        }
        // Followed dynamically (a multi-part map, or a listened-for timing): speed 1 with the
        // delay kept at the map's by the snapshot sink; listened-for timings are also checked
        // ahead as the film plays.
        let delay = ((map.delay_at(now) * 1000.0).round() as i64).clamp(-60_000, 60_000);
        if let Ok(mut active) = self.active_sync.lock() {
            *active = Some(nuvio_core::sync_memory::ActiveSyncMap::new(
                map.clone(),
                sid,
                key,
                delay,
            ));
        }
        if listened {
            let cues = self
                .ear_target
                .borrow()
                .as_ref()
                .map(|target| target.cues.clone())
                .unwrap_or_default();
            if let Ok(mut check) = self.check_ahead.lock() {
                *check = Some(CheckState {
                    ahead: nuvio_core::sync_memory::CheckAhead::new(places, now),
                    cues,
                    by: by.to_string(),
                    running: false,
                    pending: None,
                    cancel: Arc::new(AtomicBool::new(false)),
                });
            }
        } else if let Ok(mut check) = self.check_ahead.lock() {
            *check = None;
        }
        player.send(PlayerCommand::SetSubtitleSpeed { speed: 1.0 });
        player.send(PlayerCommand::SetSubtitleDelay { ms: delay });
        if by == "the video's own subtitles" {
            self.player_widget
                .set_sync_status(&t("تم الضبط طوال الفيلم مع ترجمة الفيديو"));
        } else if map.parts().len() > 1 {
            self.player_widget
                .set_sync_status(&t("تم الضبط طوال الفيلم"));
        } else {
            self.player_widget
                .set_sync_status(&crate::gtk_ui::i18n::t_fmt(
                    "تم الضبط: {} ms",
                    &[format!("{:+}", delay)],
                ));
        }
    }

    /// Undo: takes the timing the automatic sync set off, back to what the file had before
    /// it, and forgets the remembered timing so it is not recalled again.
    fn undo_sync(&self) {
        let (delay_ms, speed, key) = self
            .before_sync
            .borrow_mut()
            .take()
            .unwrap_or((0, 1.0, None));
        let _ = self.live_follow.borrow_mut().take();
        if let Ok(mut active) = self.active_sync.lock() {
            *active = None;
        }
        if let Ok(mut check) = self.check_ahead.lock() {
            *check = None;
        }
        if let Some(player) = self.session.borrow().as_ref() {
            player.send(PlayerCommand::SetSecondarySubtitle { id: None });
            player.send(PlayerCommand::SetSubtitleSpeed { speed });
            player.send(PlayerCommand::SetSubtitleDelay { ms: delay_ms });
        }
        if let Some(key) = &key {
            let _ = self.core.app_store.forget_subtitle_sync(key);
        }
        self.player_widget
            .set_sync_status(&t("تم التراجع عن المزامنة."));
    }

    // ---------------- Watch Party (the original's party runtime, ported) ----------------

    fn party_error_text(error: nuvio_app::services::party::PartyError) -> String {
        use nuvio_app::services::party::PartyError::*;
        match error {
            NotFound => t("لا توجد حفلة بهذا الرمز."),
            Full => t("هذه الحفلة ممتلئة."),
            Removed => t("لا يمكنك الانضمام إلى هذه الحفلة."),
            Ended => t("انتهت هذه الحفلة."),
            RateLimited => t("محاولات كثيرة جداً. حاول بعد دقائق."),
            SignInRequired => t("سجّل الدخول لحساب Nuvio لاستخدام الحفلات."),
            Unavailable => t("الحفلات المشتركة غير متاحة حالياً."),
            Network => t("تعذّر الوصول للحفلة. تحقق من الاتصال."),
        }
    }

    fn current_party_key(&self) -> Option<String> {
        let item = self.playing.borrow().clone()?;
        Some(nuvio_app::services::party::party_media_key(
            &item.parent_meta_type,
            &item.parent_meta_id,
            item.season_number.map(i64::from),
            item.episode_number.map(i64::from),
        ))
    }

    fn current_party_media(&self) -> Option<nuvio_app::services::party::PartyMedia> {
        let item = self.playing.borrow().clone()?;
        let entry = self.playing_entry.borrow().clone();
        let stream = entry
            .as_ref()
            .and_then(|entry| self.core.streams.get(&entry.key));
        let source = stream
            .as_ref()
            .map(|stream| nuvio_app::services::party::PartySource {
                info_hash: stream.info_hash.clone(),
                file_idx: stream.file_idx,
                filename: entry
                    .as_ref()
                    .and_then(|e| e.filename.clone())
                    .or_else(|| stream.behavior_hints.filename.clone()),
                video_size: entry
                    .as_ref()
                    .and_then(|e| e.video_size)
                    .or(stream.behavior_hints.video_size),
                binge_group: stream.behavior_hints.binge_group.clone(),
                addon_id: Some(stream.addon_id.clone()),
                name: entry
                    .as_ref()
                    .and_then(|e| e.name.clone().or_else(|| e.title.clone())),
            });
        Some(nuvio_app::services::party::PartyMedia {
            kind: item.content_type.clone(),
            meta_id: item.parent_meta_id.clone(),
            meta_type: item.parent_meta_type.clone(),
            video_id: Some(item.video_id.clone()),
            season: item.season_number.map(i64::from),
            episode: item.episode_number.map(i64::from),
            title: item.title.clone(),
            episode_title: item.episode_title.clone(),
            description: None,
            poster: item.poster.clone(),
            background: item.background.clone(),
            logo: item.logo.clone(),
            source,
        })
    }

    fn current_party_stream(&self) -> Option<nuvio_app::services::party::PartyStream> {
        let entry = self.playing_entry.borrow().clone()?;
        if self.playing_audio_url.borrow().is_some() {
            return None;
        }
        let stream = self.core.streams.get(&entry.key)?;
        let url = self.video_url.borrow().clone()?;
        if !nuvio_app::services::party::is_shareable_stream_url(&url) {
            return None;
        }
        let mut headers = serde_json::Map::new();
        for (key, value) in self.headers.borrow().iter() {
            headers.insert(key.clone(), serde_json::Value::String(value.clone()));
        }
        Some(nuvio_app::services::party::PartyStream {
            media_key: self.current_party_key()?,
            url,
            headers,
            name: entry.name.clone(),
            description: entry.description.clone(),
            addon_name: entry.addon_name.clone(),
            addon_id: stream.addon_id.clone(),
            addon_logo: stream.addon_logo.clone(),
            filename: entry
                .filename
                .clone()
                .or_else(|| stream.behavior_hints.filename.clone()),
            video_size: entry.video_size.or(stream.behavior_hints.video_size),
            binge_group: stream.behavior_hints.binge_group.clone(),
            stream_type: stream.stream_type.clone(),
            ..Default::default()
        })
    }

    fn party_create(self: &Rc<Self>) {
        let Some(media) = self.current_party_media() else {
            self.player_widget
                .set_sync_status(&t("شغّل عنواناً أولاً لبدء حفلة."));
            return;
        };
        let party = self.core.party.clone();
        let state = self.clone();
        let runtime = self.core.runtime.handle().clone();
        run_blocking(
            "nuvio-party-create",
            move || runtime.block_on(party.create(media)),
            move |result: Result<(), nuvio_app::services::party::PartyError>| match result {
                Ok(()) => {
                    *state.party_message.borrow_mut() = None;
                    state.start_party_tick();
                    state.refresh_party_panel();
                }
                Err(error) => {
                    *state.party_message.borrow_mut() = Some(Self::party_error_text(error));
                    state.refresh_party_panel();
                }
            },
        );
    }

    fn party_join(self: &Rc<Self>, code: String) {
        let party = self.core.party.clone();
        let state = self.clone();
        let runtime = self.core.runtime.handle().clone();
        run_blocking(
            "nuvio-party-join",
            move || runtime.block_on(party.join(&code)),
            move |result: Result<(), nuvio_app::services::party::PartyError>| match result {
                Ok(()) => {
                    *state.party_message.borrow_mut() = None;
                    state.start_party_tick();
                    state.refresh_party_panel();
                }
                Err(error) => {
                    *state.party_message.borrow_mut() = Some(Self::party_error_text(error));
                    state.refresh_party_panel();
                }
            },
        );
    }

    fn party_preview(self: &Rc<Self>, code: String) {
        let generation = self.party_preview_gen.get() + 1;
        self.party_preview_gen.set(generation);
        let party = self.core.party.clone();
        let state = self.clone();
        let runtime = self.core.runtime.handle().clone();
        run_blocking(
            "nuvio-party-preview",
            move || runtime.block_on(party.preview(&code)),
            move |preview: nuvio_app::services::party::PartyPreview| {
                if state.party_preview_gen.get() != generation {
                    return;
                }
                let text = if let Some(error) = &preview.error {
                    nuvio_app::services::party::party_error_of(Some(error))
                        .map(Self::party_error_text)
                        .unwrap_or_else(|| t("تعذّر الوصول للحفلة. تحقق من الاتصال."))
                } else {
                    let host = preview
                        .host
                        .as_ref()
                        .map(|h| h.display_name.clone())
                        .unwrap_or_default();
                    let title = preview
                        .media
                        .as_ref()
                        .map(|m| m.title.clone())
                        .unwrap_or_default();
                    let mut text = crate::gtk_ui::i18n::t_fmt(
                        "{} · {} ({} من {} مقاعد)",
                        &[
                            format!("{}", host),
                            format!("{}", title),
                            format!("{}", preview.members),
                            format!("{}", preview.max_members),
                        ],
                    );
                    if preview.is_full() {
                        text.push_str(&t(" — ممتلئة"));
                    }
                    text
                };
                *state.party_preview_text.borrow_mut() = Some(text);
                state.refresh_party_panel();
            },
        );
    }

    fn party_leave(&self) {
        self.core.party.leave();
        *self.party_message.borrow_mut() = None;
        *self.party_preview_text.borrow_mut() = None;
    }

    fn party_end(&self) {
        self.core.party.end();
    }

    fn party_catch_up(&self) {
        self.party_tick.borrow_mut().behind = false;
        self.party_tick.borrow_mut().behind_ms = None;
        let playback = self.core.runtime.block_on(self.core.party.playback());
        if let Some(playback) = playback {
            if !playback.paused {
                if let Some(player) = self.session.borrow().as_ref() {
                    player.send(PlayerCommand::SetPaused { paused: false });
                }
            }
        }
        self.refresh_party_panel();
    }

    fn party_switch_media(&self) {
        let Some(media) = self.current_party_media() else {
            return;
        };
        let position_ms = self.last_snapshot_ms();
        self.core.party.publish_media(media.clone(), position_ms);
        self.player_widget
            .set_sync_status(&crate::gtk_ui::i18n::t_fmt(
                "تم تبديل الحفلة إلى {}",
                &[format!("{}", media.title)],
            ));
    }

    fn last_snapshot_ms(&self) -> i64 {
        match self.last.borrow().lock() {
            Ok(snapshot) => (snapshot.time_pos * 1000.0) as i64,
            Err(_) => 0,
        }
    }

    fn party_watch_with_party(self: &Rc<Self>) {
        let party = self.core.party.clone();
        let (state, shared) = self
            .core
            .runtime
            .block_on(async { (party.state().await, party.shared_stream().await) });
        let Some(party) = state.party else { return };
        let media = party.media.clone();
        self.player_widget.close_party_panel();
        self.party_tick.borrow_mut().behind = false;
        self.party_tick.borrow_mut().behind_ms = None;
        if let Some(shared) = shared.filter(|s| s.media_key == media.key()) {
            let item = playback_item_from_party_media(&media);
            let title = item.title.clone();
            let headers: Vec<(String, String)> = shared
                .headers
                .iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect();
            let request = LoadRequest {
                url: shared.url.clone(),
                headers,
                start_seconds: 0.0,
                paused: false,
                video: playback::video_config(&self.core, true),
                audio_url: None,
            };
            *self.playing_entry.borrow_mut() = None;
            *self.playing_audio_url.borrow_mut() = None;
            if let Err(error) = self.open_player(request, title, Some(item), None, false) {
                self.alert(&t("تعذّر التشغيل"), &crate::gtk_ui::i18n::localize(&error));
            }
            return;
        }
        // No shared stream: match our own sources against the host's source, else details.
        let core = self.core.clone();
        let state = self.clone();
        let media_for_search = media.clone();
        let media_for_callback = media.clone();
        run_blocking(
            "nuvio-party-match",
            move || -> Option<StreamEntry> {
                let source = media_for_search.source.clone()?;
                let video_id = media_for_search
                    .video_id
                    .clone()
                    .unwrap_or_else(|| media_for_search.meta_id.clone());
                let groups = core
                    .runtime
                    .block_on(nuvio_app::streams::search(
                        &core.addons.client,
                        &core.streams,
                        &media_for_search.meta_type,
                        &video_id,
                        Some(core.active_profile()),
                    ))
                    .ok()?;
                for group in groups {
                    for entry in group.streams {
                        if let Some(stream) = core.streams.get(&entry.key) {
                            if source.matches(&stream) {
                                return Some(entry);
                            }
                        }
                    }
                }
                None
            },
            move |matched: Option<StreamEntry>| {
                let item = playback_item_from_party_media(&media_for_callback);
                match matched {
                    Some(entry) => state.play_entry(entry, item),
                    None => state.preview(meta_preview_from_party_media(&media_for_callback)),
                }
            },
        );
    }

    fn refresh_party_panel(&self) {
        let party = self.core.party.clone();
        let (state, messages, unread, enabled, can_use) = self.core.runtime.block_on(async {
            (
                party.state().await,
                party.chat_messages().await,
                party.chat_unread().await,
                party.enabled().await,
                party.can_use().await,
            )
        });
        self.player_widget.set_party_unread(unread);
        if !self.player_widget.party_panel_visible() {
            return;
        }
        let current = self.playing.borrow().clone();
        let view = crate::gtk_ui::player_menus::PartyPanelView {
            party: state.party.clone(),
            busy: state.busy,
            can_start: can_use,
            supported: enabled,
            messages,
            behind_ms: {
                let tick = self.party_tick.borrow();
                if tick.behind { tick.behind_ms } else { None }
            },
            current_key: self.current_party_key(),
            current_title: current.as_ref().map(|item| item.title.clone()),
            can_share: self.current_party_stream().is_some(),
            preview_text: self.party_preview_text.borrow().clone(),
            message: self.party_message.borrow().clone(),
        };
        self.player_widget.set_party_view(&view);
    }

    fn start_party_tick(self: &Rc<Self>) {
        if self.party_tick_source.borrow().is_some() {
            return;
        }
        *self.party_events.borrow_mut() = Some(self.core.party.subscribe_events());
        *self.party_notices.borrow_mut() = Some(self.core.party.subscribe_notices());
        *self.party_tick.borrow_mut() = PartyTickState::default();
        let state = self.clone();
        let source = glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
            state.party_tick()
        });
        *self.party_tick_source.borrow_mut() = Some(source);
    }

    fn stop_party_tick(&self) {
        if let Some(id) = self.party_tick_source.borrow_mut().take() {
            id.remove();
        }
        *self.party_events.borrow_mut() = None;
        *self.party_notices.borrow_mut() = None;
        *self.party_tick.borrow_mut() = PartyTickState::default();
    }

    fn party_send_cmd(&self, command: PlayerCommand) {
        if let Some(player) = self.session.borrow().as_ref() {
            player.send(command);
        }
    }

    fn party_seek_to(&self, position_ms: i64, duration_ms: i64) {
        let target = position_ms.clamp(0, i64::MAX);
        let seconds = target as f64 / 1000.0;
        self.party_send_cmd(PlayerCommand::Seek {
            seconds: if duration_ms > 0 {
                seconds.min(duration_ms as f64 / 1000.0)
            } else {
                seconds
            },
            relative: false,
        });
    }

    fn party_tick(&self) -> glib::ControlFlow {
        use nuvio_app::services::party::{
            PartyAction, PartyCorrection, PartyEvent, PartyMemberStatus, PartySync,
        };
        // Drain room events and notices into the status line / media handling.
        let mut stop = false;
        if let Some(rx) = self.party_events.borrow_mut().as_mut() {
            loop {
                match rx.try_recv() {
                    Ok(PartyEvent::MemberJoined(name)) => {
                        self.player_widget
                            .set_sync_status(&crate::gtk_ui::i18n::t_fmt(
                                "{} انضم إلى الحفلة",
                                &[format!("{}", name)],
                            ));
                    }
                    Ok(PartyEvent::MemberLeft(name)) => {
                        self.player_widget
                            .set_sync_status(&crate::gtk_ui::i18n::t_fmt(
                                "{} غادر الحفلة",
                                &[format!("{}", name)],
                            ));
                    }
                    Ok(PartyEvent::Removed) => {
                        self.player_widget
                            .set_sync_status(&t("تمت إزالتك من الحفلة."));
                        stop = true;
                    }
                    Ok(PartyEvent::Ended) => {
                        self.player_widget
                            .set_sync_status(&t("انتهت الحفلة المشتركة."));
                        stop = true;
                    }
                    Ok(PartyEvent::MediaChanged(media)) => self.handle_party_media_change(media),
                    Ok(PartyEvent::ControlChanged(true)) => {
                        self.player_widget
                            .set_sync_status(&t("المضيف وحده يتحكم بالتشغيل الآن"));
                    }
                    Ok(PartyEvent::ControlChanged(false)) => {
                        self.player_widget
                            .set_sync_status(&t("الجميع يستطيع التحكم بالتشغيل الآن"));
                    }
                    Err(_) => break,
                }
            }
        }
        let mut noticed = false;
        if let Some(rx) = self.party_notices.borrow_mut().as_mut() {
            loop {
                match rx.try_recv() {
                    Ok(notice) => {
                        noticed = true;
                        let text = match notice.action {
                            PartyAction::Paused => crate::gtk_ui::i18n::t_fmt(
                                "{} أوقف التشغيل",
                                &[format!("{}", notice.name)],
                            ),
                            PartyAction::Resumed => crate::gtk_ui::i18n::t_fmt(
                                "{} استأنف التشغيل",
                                &[format!("{}", notice.name)],
                            ),
                            PartyAction::Seeked => crate::gtk_ui::i18n::t_fmt(
                                "{} تخطى إلى {}",
                                &[
                                    format!("{}", notice.name),
                                    format!("{}", format_party_clock(notice.position_ms)),
                                ],
                            ),
                            PartyAction::Speed => crate::gtk_ui::i18n::t_fmt(
                                "{} غيّر السرعة إلى {}×",
                                &[format!("{}", notice.name), format!("{:.2}", notice.rate)],
                            ),
                        };
                        self.player_widget.set_sync_status(&text);
                    }
                    Err(_) => break,
                }
            }
        }
        if stop {
            self.stop_party_tick();
            self.refresh_party_panel();
            return glib::ControlFlow::Break;
        }

        let service = self.core.party.clone();
        let (state, playback, shared) = self.core.runtime.block_on(async {
            (
                service.state().await,
                service.playback().await,
                service.shared_stream().await,
            )
        });
        let Some(party) = state.party.clone() else {
            self.stop_party_tick();
            self.refresh_party_panel();
            return glib::ControlFlow::Break;
        };
        let snapshot = self
            .last
            .borrow()
            .lock()
            .map(|snapshot| snapshot.clone())
            .unwrap_or_default();
        let position_ms = (snapshot.time_pos * 1000.0) as i64;
        let duration_ms = (snapshot.duration * 1000.0) as i64;
        let now_ms = service.now_ms();
        let synced = self.current_party_key().as_deref() == Some(party.media.key().as_str());
        let has_session = self.session.borrow().is_some();
        let mut tick = self.party_tick.borrow_mut();

        // Presence reporting (status triple, like the original tick).
        let behind_gap = if tick.behind && synced {
            playback.as_ref().map(|playback| {
                PartySync::expected_position_ms(playback, now_ms, duration_ms) - position_ms
            })
        } else {
            None
        };
        if snapshot.buffering {
            if tick.buffering_since.is_none() {
                tick.buffering_since = Some(std::time::Instant::now());
            }
        } else {
            tick.buffering_since = None;
        }
        let status = if snapshot.error.is_some() || self.playing.borrow().is_none() {
            PartyMemberStatus::Browsing
        } else if behind_gap.is_some() {
            PartyMemberStatus::Behind
        } else if !snapshot.loaded {
            PartyMemberStatus::Loading
        } else if snapshot.buffering
            && tick
                .buffering_since
                .map(|since| since.elapsed() > std::time::Duration::from_millis(1000))
                .unwrap_or(false)
        {
            PartyMemberStatus::Buffering
        } else {
            PartyMemberStatus::Ready
        };
        let reported_behind = behind_gap
            .filter(|_| status == PartyMemberStatus::Behind)
            .map(PartySync::reported_gap_ms);
        let triple = (
            status,
            self.current_party_key().unwrap_or_default(),
            reported_behind,
        );
        if tick.last_status.as_ref() != Some(&triple) {
            tick.last_status = Some(triple);
            service.set_local_status(status, self.current_party_key(), reported_behind);
        }

        if !synced || !has_session || snapshot.error.is_some() {
            if let Some(rate) = tick.nudge_rate.take() {
                let _ = rate;
                let restore = playback.as_ref().map(|p| p.rate).unwrap_or(1.0);
                self.party_send_cmd(PlayerCommand::SetSpeed {
                    speed: restore as f64,
                });
            }
            drop(tick);
            self.refresh_party_panel();
            return glib::ControlFlow::Continue;
        }

        let Some(playback) = playback else {
            if party.is_host() && snapshot.loaded && !tick.published_initial {
                tick.published_initial = true;
                service.publish_playback(snapshot.paused, position_ms, snapshot.speed as f32);
            }
            drop(tick);
            self.refresh_party_panel();
            return glib::ControlFlow::Continue;
        };
        tick.published_initial = true;

        // Behind mode: hold local playback paused until the party is rejoinable.
        if tick.behind && party.can_control() {
            tick.behind = false;
            tick.behind_ms = None;
        }
        if tick.behind {
            let gap = PartySync::expected_position_ms(&playback, now_ms, duration_ms) - position_ms;
            let playing = !snapshot.paused && !snapshot.buffering;
            if PartySync::should_rejoin(gap, playing) {
                tick.behind = false;
                tick.behind_ms = None;
                if !party.can_control() {
                    self.player_widget
                        .set_sync_status(&t("عدت متزامناً مع الحفلة"));
                }
            } else {
                if !snapshot.paused {
                    self.party_send_cmd(PlayerCommand::SetPaused { paused: true });
                }
                let shown = tick.behind_ms;
                if shown.is_none() || (gap - shown.unwrap_or(0)).abs() >= 1000 {
                    tick.behind_ms = Some(gap.max(0));
                }
                tick.was_behind = true;
                if let Some(rate) = tick.nudge_rate.take() {
                    let _ = rate;
                    self.party_send_cmd(PlayerCommand::SetSpeed {
                        speed: playback.rate as f64,
                    });
                }
                tick.mismatch_since = None;
                drop(tick);
                self.refresh_party_panel();
                return glib::ControlFlow::Continue;
            }
        }
        if tick.was_behind {
            tick.was_behind = false;
            tick.last_seq = None;
            tick.behind_ms = None;
            if !party.can_control() {
                self.player_widget
                    .set_sync_status(&t("عدت متزامناً مع الحفلة"));
            }
        }

        let expected = PartySync::expected_position_ms(&playback, now_ms, duration_ms);

        // New authoritative state: apply pause/seek/rate at once.
        let identity = (playback.seq, playback.member_id.clone().unwrap_or_default());
        if tick.last_seq.as_ref() != Some(&identity) {
            let forced = tick.last_seq.is_none();
            tick.last_seq = Some(identity);
            if snapshot.paused != playback.paused {
                self.party_send_cmd(PlayerCommand::SetPaused {
                    paused: playback.paused,
                });
            }
            let own = playback.member_id.as_deref() == Some(party.member_id.as_str()) && !forced;
            if (!own || playback.paused)
                && (position_ms - expected).abs() > PartySync::PAUSED_TOLERANCE_MS
            {
                let target = if playback.paused {
                    expected
                } else {
                    expected + tick.seek_lead_ms
                };
                self.party_seek_to(target, duration_ms);
                tick.measure_seek_lead = !playback.paused;
            }
            tick.last_seek_at = Some(std::time::Instant::now());
            if tick.nudge_rate.is_none() && (snapshot.speed as f32 - playback.rate).abs() > 0.01 {
                self.party_send_cmd(PlayerCommand::SetSpeed {
                    speed: playback.rate as f64,
                });
            }
            tick.mismatch_since = None;
            drop(tick);
            self.refresh_party_panel();
            return glib::ControlFlow::Continue;
        }

        // Publish local toggles/seeks/speed (controllers) when we may control.
        if party.can_control() {
            let mut publish: Option<(bool, i64, f32)> = None;
            if tick.prev_paused.is_some() && tick.prev_paused != Some(snapshot.paused) {
                publish = Some((snapshot.paused, position_ms, playback.rate));
            }
            let effective_rate = tick.nudge_rate.unwrap_or(playback.rate);
            if (snapshot.speed as f32 - effective_rate).abs() > 0.01
                && (snapshot.speed - tick.prev_speed).abs() > 0.001
            {
                tick.nudge_rate = None;
                publish = Some((snapshot.paused, position_ms, snapshot.speed as f32));
            }
            if publish.is_none() && (position_ms - expected).abs() > 2000 {
                publish = Some((snapshot.paused, position_ms, playback.rate));
            }
            tick.prev_paused = Some(snapshot.paused);
            tick.prev_speed = snapshot.speed;
            if let Some((paused, pos, rate)) = publish {
                service.publish_playback(paused, pos, rate);
            }
        } else {
            tick.prev_paused = Some(snapshot.paused);
            tick.prev_speed = snapshot.speed;
        }

        // Host-only: rewinding enters behind mode; skipping ahead is reverted with a note.
        if !party.can_control() && !tick.behind {
            if position_ms < expected - PartySync::REJOIN_GAP_MS {
                tick.behind = true;
                tick.behind_ms = Some((expected - position_ms).max(0));
                if !snapshot.paused {
                    self.party_send_cmd(PlayerCommand::SetPaused { paused: true });
                }
                self.player_widget
                    .set_sync_status(&t("أنت متأخر عن الحفلة"));
                drop(tick);
                self.refresh_party_panel();
                return glib::ControlFlow::Continue;
            }
            if position_ms > expected + PartySync::REJOIN_GAP_MS {
                self.party_seek_to(expected, duration_ms);
                tick.last_seek_at = Some(std::time::Instant::now());
                let note_due = tick
                    .host_note_at
                    .map(|at| at.elapsed() > std::time::Duration::from_secs(5))
                    .unwrap_or(true);
                if note_due {
                    tick.host_note_at = Some(std::time::Instant::now());
                    self.player_widget
                        .set_sync_status(&t("المضيف وحده يتحكم بالتشغيل"));
                }
                drop(tick);
                self.refresh_party_panel();
                return glib::ControlFlow::Continue;
            }
        }

        if snapshot.buffering || snapshot.ended || !snapshot.loaded {
            tick.mismatch_since = None;
            drop(tick);
            self.refresh_party_panel();
            return glib::ControlFlow::Continue;
        }

        // Sustained local toggle against the party state (non-controllers follow it).
        let local_playing = !snapshot.paused;
        let desired_playing = !playback.paused;
        if local_playing != desired_playing {
            let since = *tick
                .mismatch_since
                .get_or_insert_with(std::time::Instant::now);
            if since.elapsed() > std::time::Duration::from_millis(1200) {
                tick.mismatch_since = None;
                if party.can_control() {
                    service.publish_playback(snapshot.paused, position_ms, playback.rate);
                } else if local_playing {
                    self.party_send_cmd(PlayerCommand::SetPaused {
                        paused: playback.paused,
                    });
                } else {
                    tick.behind = true;
                    self.party_send_cmd(PlayerCommand::SetPaused { paused: true });
                }
            }
            drop(tick);
            self.refresh_party_panel();
            return glib::ControlFlow::Continue;
        }
        tick.mismatch_since = None;

        // Drift correction (settled + due), like the original's correction loop.
        let settled = tick
            .last_seek_at
            .map(|at| at.elapsed() > std::time::Duration::from_millis(2500))
            .unwrap_or(true);
        let due = tick
            .last_correction_at
            .map(|at| at.elapsed() >= std::time::Duration::from_millis(500))
            .unwrap_or(true);
        if settled && due {
            tick.last_correction_at = Some(std::time::Instant::now());
            let drift = position_ms - expected;
            if tick.measure_seek_lead && !playback.paused {
                tick.measure_seek_lead = false;
                if drift.abs() < 3000 {
                    tick.seek_lead_ms = (tick.seek_lead_ms - drift).clamp(0, 3000);
                }
            }
            match PartySync::correction(position_ms, expected, &playback, tick.nudge_rate.is_some())
            {
                PartyCorrection::Seek(target) => {
                    if tick.nudge_rate.take().is_some() {
                        self.party_send_cmd(PlayerCommand::SetSpeed {
                            speed: playback.rate as f64,
                        });
                    }
                    let target = if playback.paused {
                        target
                    } else {
                        target + tick.seek_lead_ms
                    };
                    self.party_seek_to(target, duration_ms);
                    tick.last_seek_at = Some(std::time::Instant::now());
                    tick.measure_seek_lead = !playback.paused;
                }
                PartyCorrection::Nudge(rate) => {
                    if tick.nudge_rate != Some(rate) {
                        tick.nudge_rate = Some(rate);
                        self.party_send_cmd(PlayerCommand::SetSpeed { speed: rate as f64 });
                    }
                }
                PartyCorrection::InSync => {
                    if tick.nudge_rate.take().is_some() {
                        self.party_send_cmd(PlayerCommand::SetSpeed {
                            speed: playback.rate as f64,
                        });
                    }
                }
            }
        }
        drop(tick);

        // Host stream sharing follows the current source.
        if party.is_host() && party.sharing {
            let current = self.current_party_stream();
            if current != shared {
                service.share_stream(current);
            }
        }
        if !noticed {
            self.update_party_pill(&party, &playback);
        }
        self.refresh_party_panel();
        glib::ControlFlow::Continue
    }

    fn update_party_pill(
        &self,
        party: &nuvio_app::services::party::ActiveParty,
        playback: &nuvio_app::services::party::PartyPlayback,
    ) {
        // Waiting/reconnecting/behind messages pinned like the original's status pill.
        let mut message: Option<String> = None;
        if !party.connected {
            message = Some(t("جارٍ إعادة الاتصال"));
        } else if playback.paused && playback.waiting {
            let names: Vec<String> =
                nuvio_app::services::party::PartySync::waiting_member_ids(party, &HashSet::new())
                    .iter()
                    .filter(|id| **id != party.member_id)
                    .filter_map(|id| party.member(id).map(|m| m.display_name.clone()))
                    .collect();
            message = Some(if names.is_empty() {
                t("بانتظار الجميع")
            } else {
                crate::gtk_ui::i18n::t_fmt("بانتظار {}", &[format!("{}", names.join(&t("، ")))])
            });
        }
        {
            let tick = self.party_tick.borrow();
            if message.is_none() && tick.behind {
                message = Some(if tick.behind_ms.is_some() {
                    crate::gtk_ui::i18n::t_fmt(
                        "أنت متأخر {} عن الحفلة",
                        &[format_party_clock(tick.behind_ms.unwrap_or(0))],
                    )
                } else {
                    t("أُوقف مؤقتاً من أجلك")
                });
            }
        }
        if let Some(message) = message {
            self.player_widget.set_sync_status(&message);
        }
    }

    fn handle_party_media_change(&self, media: nuvio_app::services::party::PartyMedia) {
        if self.current_party_key().as_deref() == Some(media.key().as_str()) {
            return;
        }
        let same_series = self
            .playing
            .borrow()
            .as_ref()
            .map(|item| {
                media.meta_id == item.parent_meta_id && media.meta_type == item.parent_meta_type
            })
            .unwrap_or(false);
        if same_series {
            self.preview(meta_preview_from_party_media(&media));
            return;
        }
        self.player_widget.popup_party();
    }

    /// "مزامنة مع ترجمة الفيديو": times the loaded subtitle against the video's own embedded
    /// subtitles (the whole film, from their index), falling back to other addon files of the
    /// same language. Automatic after a load when the profile asks for it (`manual=false`: a
    /// remembered timing applies at once); by hand it forgets the remembered timing first.
    fn start_reference_sync(self: &Rc<Self>, manual: bool) {
        let Some(target) = self.ear_target.borrow().clone() else {
            self.player_widget
                .set_sync_status(&t("لا توجد ترجمة خارجية لهذه الجلسة."));
            return;
        };
        let Some(sub_url) = target.url.clone() else {
            self.player_widget
                .set_sync_status(&t("لا توجد ترجمة خارجية لهذه الجلسة."));
            return;
        };
        // By hand on a built-in track: it came timed for this file, nothing to sync.
        // (The automatic path is exempt: right after a load the snapshot may still
        // name the built-in track while the external file is being attached.)
        if manual && self.builtin_subtitle_selected() {
            self.player_widget
                .set_sync_status(&t("الترجمة المضمّنة مضبوطة أصلاً؛ حمّل ترجمة خارجية أولاً."));
            return;
        }
        let (duration, _now, sub_delay) = {
            let last = self.last.borrow();
            match last.lock() {
                Ok(snapshot) => (snapshot.duration, snapshot.time_pos, snapshot.sub_delay_ms),
                Err(_) => (0.0, 0.0, 0),
            }
        };
        if duration <= 90.0 {
            self.player_widget
                .set_sync_status(&t("الفيديو قصير جداً للمزامنة."));
            return;
        }
        // The viewer's own timing comes first on an automatic run.
        if !manual
            && sub_delay != 0
            && self
                .active_sync
                .lock()
                .map(|active| active.is_none())
                .unwrap_or(true)
        {
            self.player_widget.set_sync_status(&t(
                "توقيتك اليدوي أولًا. استخدم «مزامنة مع ترجمة الفيديو» لاستبداله.",
            ));
            return;
        }
        let key = self.sync_memory_key(duration, &sub_url);
        if manual {
            if let Some(key) = &key {
                let _ = self.core.app_store.forget_subtitle_sync(key);
            }
        } else if let Some(key) = &key {
            if let Ok(Some(entry)) = self.core.app_store.recalled_subtitle_sync(key) {
                let by = entry.by.clone();
                let follow = by != "the video's own subtitles";
                self.activate_sync_map(&entry.map, &by, Some(key.clone()), follow, 1);
                return;
            }
        }
        if self.ref_sync_running.replace(true) {
            self.player_widget
                .set_sync_status(&t("جارٍ المقارنة مع ترجمة الفيديو…"));
            return;
        }
        let Some(video_url) = self.video_url.borrow().clone() else {
            self.ref_sync_running.set(false);
            self.player_widget
                .set_sync_status(&t("لا يوجد فيديو قيد التشغيل."));
            return;
        };
        let headers: std::collections::BTreeMap<String, String> =
            self.headers.borrow().iter().cloned().collect();
        let others: Vec<(String, String)> = self
            .subtitle_found
            .borrow()
            .iter()
            .filter(|found| found.url != sub_url)
            .map(|found| (found.url.clone(), found.language.clone()))
            .collect();
        let session = self.subtitle_session.get();
        let core = self.core.clone();
        let want_lang = target.language.clone();
        let target_cues = target.cues.clone();
        let state = self.clone();
        self.player_widget
            .set_sync_status(&t("جارٍ المقارنة مع ترجمة الفيديو…"));
        run_blocking(
            "nuvio-autosync-ref",
            move || -> Result<Option<nuvio_core::sync_memory::SyncMap>, String> {
                let mut references: Vec<Vec<SyncCue>> = Vec::new();
                if video_url.starts_with("http://") || video_url.starts_with("https://") {
                    if let Ok(tracks) =
                        core.runtime
                            .block_on(nuvio_core::embedded_subs::load_embedded_tracks(
                                &video_url, &headers,
                            ))
                    {
                        let tracks: Vec<_> = tracks
                            .into_iter()
                            .filter(|track| track.cues.len() >= 4)
                            .collect();
                        if let Some(reference) = nuvio_core::autosync_map::pick_reference_track(
                            &tracks,
                            want_lang.as_deref(),
                        ) {
                            let video = nuvio_core::autosync_map::spans_of(&reference.cues);
                            let file = nuvio_core::autosync_map::spans_of(&target_cues);
                            let known_end =
                                video.last().map(|line| line.1).unwrap_or(0.0).max(duration) + 1.0;
                            let verdict = nuvio_core::autosync_map::fit_subtitles(
                                &video,
                                &file,
                                &[(0.0, known_end)],
                                true,
                            );
                            eprintln!(
                                "[gtk4][autosync] vs embedded {} ({:?}): {:?} {}",
                                reference.id, reference.language, verdict.kind, verdict.why
                            );
                            if verdict.kind == nuvio_core::autosync_map::AutoSyncKind::Fits {
                                return Ok(verdict.map);
                            }
                        }
                        references.extend(tracks.into_iter().map(|track| track.cues));
                    }
                }
                for (n, (other_url, other_lang)) in others.iter().enumerate() {
                    if references.len() >= 3 {
                        break;
                    }
                    if want_lang.is_some()
                        && nuvio_app::services::playback::normalize_language(other_lang)
                            != want_lang
                    {
                        continue;
                    }
                    let downloaded =
                        core.runtime
                            .block_on(nuvio_app::services::subtitles::download(
                                &core.addons.client,
                                other_url,
                                &format!("gtk-autosync-ref-{n}"),
                            ));
                    if let Ok(file) = downloaded {
                        if let Ok(bytes) = std::fs::read(&file) {
                            let cues = nuvio_core::autosync::parse_cues(
                                &String::from_utf8_lossy(&bytes),
                                other_url,
                            );
                            if cues.len() >= 4 {
                                references.push(cues);
                            }
                        }
                    }
                }
                if references.is_empty() {
                    return Ok(None);
                }
                Ok(
                    nuvio_core::autosync::compute_alignment_v2(&target_cues, &references).map(
                        |alignment| {
                            nuvio_core::sync_memory::SyncMap::single(
                                alignment.scale,
                                alignment.intercept_ms as f64 / 1000.0,
                            )
                        },
                    ),
                )
            },
            move |result: Result<Option<nuvio_core::sync_memory::SyncMap>, String>| {
                state.ref_sync_running.set(false);
                if session != state.subtitle_session.get() {
                    return;
                }
                match result {
                    Ok(Some(map)) => {
                        state.activate_sync_map(&map, "the video's own subtitles", key, false, 0)
                    }
                    Ok(None) => {
                        if state.start_live_follow(manual) {
                            state
                                .player_widget
                                .set_sync_status(&t("يتابع ترجمة الفيديو أثناء التشغيل…"));
                        } else {
                            state
                                .player_widget
                                .set_sync_status(&t("لم يُعثر على تطابق واضح مع ترجمة الفيديو."));
                        }
                    }
                    Err(error) => state
                        .player_widget
                        .set_sync_status(&crate::gtk_ui::i18n::t_fmt(
                            "تعذّرت المقارنة: {}",
                            &[format!("{}", error)],
                        )),
                }
            },
        );
    }

    /// Starts following the video's own subtitles as they play (hidden secondary track).
    /// Never over a timing of the viewer's own, unless asked by hand (`manual`).
    fn start_live_follow(&self, manual: bool) -> bool {
        let Some(target) = self.ear_target.borrow().clone() else {
            return false;
        };
        let (sub_delay, time_pos, duration, tracks) = {
            let last = self.last.borrow();
            match last.lock() {
                Ok(snapshot) => (
                    snapshot.sub_delay_ms,
                    snapshot.time_pos,
                    snapshot.duration,
                    snapshot.tracks.clone(),
                ),
                Err(_) => return false,
            }
        };
        if !manual
            && sub_delay != 0
            && self
                .active_sync
                .lock()
                .map(|active| active.is_none())
                .unwrap_or(true)
        {
            return false;
        }
        let Some(sid) = pick_secondary_sid_sync(&tracks, target.language.as_deref()) else {
            return false;
        };
        let key = target
            .url
            .clone()
            .and_then(|url| self.sync_memory_key(duration, &url));
        *self.live_follow.borrow_mut() = Some(LiveFollow {
            collector: nuvio_core::autosync_map::AutoSyncCollector::new(
                nuvio_core::autosync_map::spans_of(&target.cues),
            ),
            sid: sid.clone(),
            last_text: String::new(),
            last_text_start: time_pos,
            lines_at_last_look: 0,
            base_delay_ms: sub_delay,
            key,
            disabled: false,
            running: Arc::new(AtomicBool::new(false)),
            stop_requested: Arc::new(AtomicBool::new(false)),
        });
        if let Ok(mut pending) = self.live_pending.lock() {
            *pending = None;
        }
        if let Some(player) = self.session.borrow().as_ref() {
            player.send(PlayerCommand::SetSecondarySubtitle { id: Some(sid) });
            return true;
        }
        false
    }

    /// One poll of live following: apply a fitted verdict, collect the secondary track's
    /// lines as they show, and look again every few lines (on a worker thread).
    fn live_follow_poll(&self) {
        if self.live_follow.borrow().is_none() {
            return;
        }
        let (time_pos, text, sub_delay, sid_now, duration, tracks_now, sub_since) = {
            let last = self.last.borrow();
            match last.lock() {
                Ok(snapshot) => (
                    snapshot.time_pos,
                    snapshot.secondary_sub_text.clone(),
                    snapshot.sub_delay_ms,
                    snapshot.sid.clone(),
                    snapshot.duration,
                    snapshot.tracks.clone(),
                    snapshot.secondary_sub_since,
                ),
                Err(_) => return,
            }
        };
        let _ = duration;
        // A built-in subtitle is on now: nothing times it (it came timed for this file), and
        // no listened-for timing follows it.
        let built_in_now = builtin_is_selected(sid_now.as_deref(), &tracks_now);
        if built_in_now {
            let _ = self.live_follow.borrow_mut().take();
            let _ = self.ear_target.borrow_mut().take();
            if let Ok(mut active) = self.active_sync.lock() {
                *active = None;
            }
            if let Ok(mut check) = self.check_ahead.lock() {
                *check = None;
            }
            if let Some(player) = self.session.borrow().as_ref() {
                player.send(PlayerCommand::SetSecondarySubtitle { id: None });
            }
            return;
        }
        // The viewer's own timing comes first.
        let active_present = self
            .active_sync
            .lock()
            .map(|active| active.is_some())
            .unwrap_or(false);
        {
            let mut live = self.live_follow.borrow_mut();
            if let Some(live) = live.as_mut() {
                if !active_present && sub_delay != live.base_delay_ms {
                    live.disabled = true;
                }
            }
        }
        let pending = self
            .live_pending
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        if let Some(map) = pending {
            let (disabled, key) = {
                let live = self.live_follow.borrow();
                match live.as_ref() {
                    Some(live) => (live.disabled, live.key.clone()),
                    None => (true, None),
                }
            };
            if !disabled {
                self.activate_sync_map(&map, "the video's own subtitles", key.clone(), false, 0);
                if let Some(k) = &key {
                    let _ = self.core.app_store.remember_subtitle_sync(
                        k.clone(),
                        map.clone(),
                        "the video's own subtitles",
                    );
                }
                eprintln!("[gtk4][autosync] following the video's own subtitles: {map}");
            }
        }
        let stop_now = self
            .live_follow
            .borrow()
            .as_ref()
            .is_some_and(|live| live.stop_requested.load(Ordering::Relaxed));
        if stop_now {
            let _ = self.live_follow.borrow_mut().take();
            if let Some(player) = self.session.borrow().as_ref() {
                player.send(PlayerCommand::SetSecondarySubtitle { id: None });
            }
            eprintln!(
                "[gtk4][autosync] following the video's own subtitles: no clear match, stopped listening"
            );
            return;
        }
        let spawn = {
            let mut live = self.live_follow.borrow_mut();
            let Some(live) = live.as_mut() else { return };
            live.collector.position(time_pos.max(0.0));
            let mut spawn = None;
            if text != live.last_text {
                if !live.last_text.is_empty() {
                    // The line ended when the new text appeared (stamped by the event loop).
                    let ended = if sub_since > 0.0 { sub_since } else { time_pos };
                    live.collector.line(live.last_text_start, ended);
                    let pending_none = self
                        .live_pending
                        .lock()
                        .map(|slot| slot.is_none())
                        .unwrap_or(true);
                    if !live.running.load(Ordering::Relaxed)
                        && pending_none
                        && live.collector.line_count() >= nuvio_core::autosync_map::MIN_LINES
                        && live.collector.line_count() - live.lines_at_last_look >= 8
                    {
                        live.running.store(true, Ordering::Relaxed);
                        live.lines_at_last_look = live.collector.line_count();
                        spawn = Some((
                            live.collector.heard(),
                            live.collector.file_spans(),
                            live.collector.played(),
                            self.live_pending.clone(),
                            live.running.clone(),
                            live.stop_requested.clone(),
                        ));
                    }
                }
                live.last_text = text.clone();
                live.last_text_start = if sub_since > 0.0 { sub_since } else { time_pos };
            }
            spawn
        };
        if let Some((heard, file, played, pending_arc, running_arc, stop_arc)) = spawn {
            std::thread::spawn(move || {
                let verdict =
                    nuvio_core::autosync_map::fit_subtitles(&heard, &file, &played, false);
                if diag_enabled() {
                    eprintln!(
                        "[gtk4][autosync] live fit on {} lines: {:?} {}",
                        heard.len(),
                        verdict.kind,
                        verdict.why
                    );
                }
                if verdict.kind == nuvio_core::autosync_map::AutoSyncKind::Fits {
                    if let Ok(mut slot) = pending_arc.lock() {
                        *slot = verdict.map;
                    }
                } else if heard.len() >= nuvio_core::autosync_map::AutoSyncCollector::MAX_LINES {
                    stop_arc.store(true, Ordering::Relaxed);
                }
                running_arc.store(false, Ordering::Relaxed);
            });
        }
    }

    /// What a timing found for this playback and subtitle file is remembered by: the title
    /// and episode, the release (the video file's name), the stream's length and the file
    /// itself (`nuvio_core::sync_memory::sync_key`). `None` until the item and length are known.
    fn sync_memory_key(&self, duration: f64, subtitle_url: &str) -> Option<String> {
        let item = self.playing.borrow().clone()?;
        let video_url = self.video_url.borrow().clone().unwrap_or_default();
        nuvio_core::sync_memory::sync_key(
            if item.content_type.eq_ignore_ascii_case("movie") {
                "movie"
            } else {
                "tv"
            },
            &item.parent_meta_id,
            &item.video_id,
            nuvio_app::services::subtitles::filename_from_url(&video_url)
                .as_deref()
                .unwrap_or_default(),
            duration,
            subtitle_url,
        )
    }

    /// Whether the subtitle track now selected is built into the file.
    fn builtin_subtitle_selected(&self) -> bool {
        let last = self.last.borrow();
        match last.lock() {
            Ok(snapshot) => builtin_is_selected(snapshot.sid.as_deref(), &snapshot.tracks),
            Err(_) => false,
        }
    }

    /// "مزامنة الترجمة بالصوت": listens to the film's own sound and applies the shift/speed it
    /// finds. A second click cancels the run.
    fn start_or_cancel_ear_sync(self: &Rc<Self>) {
        if let Some(cancel) = self.ear_cancel.borrow().as_ref() {
            cancel.store(true, Ordering::Relaxed);
            if let Ok(cache) = self.whisper_engine.lock() {
                if let Some((_, engine)) = cache.as_ref() {
                    engine.abort();
                }
            }
            self.player_widget.set_sync_status(&t("جارٍ الإلغاء…"));
            return;
        }
        let Some(target) = self.ear_target.borrow().clone() else {
            self.player_widget
                .set_sync_status(&t("لا توجد ترجمة خارجية لهذه الجلسة."));
            return;
        };
        let Some(video_url) = self.video_url.borrow().clone() else {
            self.player_widget
                .set_sync_status(&t("لا يوجد فيديو قيد التشغيل."));
            return;
        };
        if self.builtin_subtitle_selected() {
            self.player_widget.set_sync_status(&t(
                "الترجمة المضمّنة مضبوطة أصلاً؛ المزامنة تكون على ترجمة خارجية محمّلة.",
            ));
            return;
        }
        if target.cues.len() < 4 {
            self.player_widget
                .set_sync_status(&t("الترجمة قصيرة جداً للمزامنة."));
            return;
        }
        let (duration, now) = {
            let last = self.last.borrow();
            let snapshot = last.lock().expect("snapshot lock");
            (snapshot.duration, snapshot.time_pos)
        };
        if duration <= 90.0 {
            self.player_widget
                .set_sync_status(&t("الفيديو قصير جداً للمزامنة بالصوت."));
            return;
        }
        // Not over a torrent: its sound comes from peers, and listening would take from the
        // film's own download.
        if self.playing_torrent.load(Ordering::Relaxed) {
            self.player_widget
                .set_sync_status(&t("لا يمكن الاستماع عبر التورنت (سيبطئ التحميل)."));
            return;
        }
        // Asked for by hand: a remembered timing for this file is forgotten and heard afresh.
        if let Some(url) = &target.url {
            if let Some(key) = self.sync_memory_key(duration, url) {
                let _ = self.core.app_store.forget_subtitle_sync(&key);
            }
        }
        let cancel = Arc::new(AtomicBool::new(false));
        *self.ear_cancel.borrow_mut() = Some(cancel.clone());
        self.player_widget.set_sync_running(true);
        self.player_widget.set_sync_status(&t("يستمع إلى الصوت…"));

        let headers = self.headers.borrow().clone();
        let (tx, rx) = mpsc::channel::<EarMessage>();
        {
            let tx_progress = tx.clone();
            let worker_cancel = cancel.clone();
            let core_worker = self.core.clone();
            let engine_cache = self.whisper_engine.clone();
            let found_w = self.subtitle_found.borrow().clone();
            let target_lang_w = target.language.clone();
            let model_path_w = if self.core.app_store.subtitle_sync_ai().unwrap_or(false) {
                let model = nuvio_app::whisper::WhisperModel::for_device();
                nuvio_app::whisper::find_model(
                    &nuvio_app::whisper::model_dir(&self.core.app_store.dir()),
                    model,
                )
            } else {
                None
            };
            std::thread::Builder::new()
                .name("nuvio-ear-sync".into())
                .spawn(move || {
                    let progress = move |value: f64| {
                        let _ = tx_progress.send(EarMessage::Progress(value));
                    };
                    // The words first when Whisper is on and its model is here (then speech).
                    let engine = model_path_w
                        .as_ref()
                        .and_then(|path| whisper_engine_for(&engine_cache, path));
                    if engine.is_some() {
                        let mut bridges: Vec<(String, Vec<SyncCue>)> = Vec::new();
                        let mut per_lang: std::collections::HashMap<String, usize> =
                            std::collections::HashMap::new();
                        for (oi, option) in found_w.iter().enumerate() {
                            let Some(lang) =
                                nuvio_app::services::playback::normalize_language(&option.language)
                            else {
                                continue;
                            };
                            if target_lang_w.as_deref() == Some(lang.as_str())
                                || per_lang.get(&lang).copied().unwrap_or(0) >= 2
                            {
                                continue;
                            }
                            if let Ok(cues) = download_cues(
                                &core_worker,
                                &option.url,
                                &format!("gtk-ear-bridge-{oi}"),
                            ) {
                                if cues.len() >= 50 {
                                    *per_lang.entry(lang.clone()).or_insert(0) += 1;
                                    bridges.push((lang, cues));
                                }
                            }
                        }
                        let mut others: Vec<(String, Vec<SyncCue>)> = Vec::new();
                        for (oi, option) in found_w.iter().enumerate() {
                            if target.url.as_deref() == Some(option.url.as_str())
                                || others.len() >= 5
                            {
                                continue;
                            }
                            if target_lang_w.is_some()
                                && nuvio_app::services::playback::normalize_language(
                                    &option.language,
                                ) != target_lang_w
                            {
                                continue;
                            }
                            if let Ok(cues) = download_cues(
                                &core_worker,
                                &option.url,
                                &format!("gtk-ear-other-{oi}"),
                            ) {
                                if cues.len() >= 50 {
                                    others.push((option.url.clone(), cues));
                                }
                            }
                        }
                        match nuvio_app::audio_sync::sync_words_by_ear(
                            &video_url,
                            &headers,
                            &target.cues,
                            target_lang_w.as_deref(),
                            duration,
                            now,
                            engine.as_deref(),
                            &bridges,
                            &others,
                            &worker_cancel,
                            &progress,
                        ) {
                            nuvio_app::audio_sync::EarWordsOutcome::Found(found) => {
                                let _ = tx.send(EarMessage::WordsDone(
                                    nuvio_app::audio_sync::EarWordsOutcome::Found(found),
                                ));
                                return;
                            }
                            nuvio_app::audio_sync::EarWordsOutcome::Cancelled => {
                                let _ = tx.send(EarMessage::Done(Outcome::Cancelled));
                                return;
                            }
                            nuvio_app::audio_sync::EarWordsOutcome::NoMatch
                            | nuvio_app::audio_sync::EarWordsOutcome::Unavailable(_) => {}
                        }
                    }
                    let outcome = sync_by_ear(
                        &video_url,
                        &headers,
                        &target.cues,
                        duration,
                        now,
                        &worker_cancel,
                        &progress,
                    );
                    let _ = tx.send(EarMessage::Done(outcome));
                })
                .ok();
        }
        let state = self.clone();
        glib::timeout_add_local(Duration::from_millis(120), move || {
            loop {
                match rx.try_recv() {
                    Ok(EarMessage::Progress(value)) => state.player_widget.set_sync_progress(value),
                    Ok(EarMessage::Done(outcome)) => {
                        state.finish_ear_sync(outcome);
                        return glib::ControlFlow::Break;
                    }
                    Ok(EarMessage::WordsDone(outcome)) => {
                        state.finish_words_sync(outcome);
                        return glib::ControlFlow::Break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => break,
                }
            }
            glib::ControlFlow::Continue
        });
    }

    fn finish_ear_sync(&self, outcome: Outcome) {
        let label = match &outcome {
            Outcome::Found(_) => "found",
            Outcome::NoMatch => "no-match",
            Outcome::Cancelled => "cancelled",
            Outcome::Unavailable(_) => "unavailable",
        };
        eprintln!("[gtk4][diag] ear sync: {label}");
        *self.ear_cancel.borrow_mut() = None;
        self.player_widget.set_sync_running(false);
        self.player_widget.set_sync_progress(1.0);
        match outcome {
            Outcome::Found(found) => {
                let delay = (found.shift * 1000.0).round() as i64;
                let duration = {
                    let last = self.last.borrow();
                    last.lock().expect("snapshot lock").duration
                };
                let key = self
                    .ear_target
                    .borrow()
                    .as_ref()
                    .and_then(|target| target.url.clone())
                    .and_then(|url| self.sync_memory_key(duration, &url));
                self.activate_sync_map(
                    &nuvio_core::sync_memory::SyncMap::single(found.scale, found.shift),
                    "the dialogue",
                    key,
                    true,
                    found.agree.max(1),
                );
                self.player_widget
                    .set_sync_status(&crate::gtk_ui::i18n::t_fmt(
                        "تم الضبط: {} ms (ثقة {})",
                        &[format!("{:+}", delay), format!("{:.2}", found.score)],
                    ));
                eprintln!(
                    "[gtk4][diag] ear sync found shift={delay}ms scale={} score={:.2}",
                    found.scale, found.score
                );
            }
            Outcome::NoMatch => self
                .player_widget
                .set_sync_status(&t("لم يُعثر على تطابق واضح.")),
            Outcome::Cancelled => self.player_widget.set_sync_status(&t("أُلغيت المزامنة.")),
            Outcome::Unavailable(message) => {
                self.player_widget
                    .set_sync_status(&crate::gtk_ui::i18n::t_fmt(
                        "تعذّر قراءة صوت الفيديو: {}",
                        &[format!("{}", message)],
                    ))
            }
        }
    }

    fn finish_words_sync(&self, outcome: nuvio_app::audio_sync::EarWordsOutcome) {
        *self.ear_cancel.borrow_mut() = None;
        self.player_widget.set_sync_running(false);
        self.player_widget.set_sync_progress(1.0);
        match outcome {
            nuvio_app::audio_sync::EarWordsOutcome::Found(found) => {
                let duration = {
                    let last = self.last.borrow();
                    last.lock().expect("snapshot lock").duration
                };
                if let Some(other_url) = &found.other_url {
                    if let Some(key) = self.sync_memory_key(duration, other_url) {
                        let _ = self.core.app_store.remember_subtitle_sync(
                            key,
                            found.map.clone(),
                            &found.by,
                        );
                    }
                    let name = self
                        .subtitle_found
                        .borrow()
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
                    self.player_widget
                        .set_sync_status(&crate::gtk_ui::i18n::t_fmt(
                            "ملف آخر بنفس اللغة يناسب هذا الفيديو: {}",
                            &[format!("{}", name)],
                        ));
                    return;
                }
                let key = self
                    .ear_target
                    .borrow()
                    .as_ref()
                    .and_then(|target| target.url.clone())
                    .and_then(|url| self.sync_memory_key(duration, &url));
                self.activate_sync_map(&found.map, &found.by, key, true, found.places);
            }
            nuvio_app::audio_sync::EarWordsOutcome::NoMatch => self
                .player_widget
                .set_sync_status(&t("لم يُعثر على تطابق واضح.")),
            nuvio_app::audio_sync::EarWordsOutcome::Cancelled => {
                self.player_widget.set_sync_status(&t("أُلغيت المزامنة."))
            }
            nuvio_app::audio_sync::EarWordsOutcome::Unavailable(message) => self
                .player_widget
                .set_sync_status(&crate::gtk_ui::i18n::t_fmt(
                    "تعذّر قراءة صوت الفيديو: {}",
                    &[format!("{}", message)],
                )),
        }
    }

    /// `NUVIO_GTK_CYCLES=N` opens/closes the test clip N times so leaks and unsafe lifecycle
    /// hand-offs (render context before mpv core) show up in a log instead of a desk check.
    fn schedule_cycle(self: &Rc<Self>, path: PathBuf) {
        let Some(total) = cycle_count() else {
            return;
        };
        let done = self.cycles.get();
        if done >= total {
            return;
        }
        let state = self.clone();
        glib::timeout_add_seconds_local_once(4, move || {
            eprintln!(
                "[gtk4][diag] cycle {}/{} closing: fds={} rss={}MB",
                done + 1,
                total,
                process_fd_count(),
                process_rss_mb()
            );
            state.close_player();
            state.cycles.set(done + 1);
            if done + 1 < total {
                let state = state.clone();
                glib::timeout_add_local_once(Duration::from_millis(400), move || {
                    if let Err(error) = state.play_file(path.clone()) {
                        eprintln!("[gtk4] cycle reload: {error}");
                    }
                });
            } else {
                eprintln!(
                    "[gtk4][diag] cycles complete: fds={} rss={}MB",
                    process_fd_count(),
                    process_rss_mb()
                );
                state.window.close();
            }
        });
    }

    /// `NUVIO_GTK_TEST_PIP=1` enters PiP two seconds after the test clip starts, returns two
    /// seconds later, probes the frame after each move and closes the window. The reparent
    /// hand-off (GLArea unrealize/realize plus the render context) is the fragile part, so it
    /// needs a scripted run: with `NUVIO_GTK_DIAG=1` both probes should print a bright frame and
    /// the log must stay free of Gtk-CRITICAL / duplicate GtkStack page warnings.
    fn schedule_pip_test(self: &Rc<Self>) {
        if std::env::var_os("NUVIO_GTK_TEST_PIP").is_none() {
            return;
        }
        let state = self.clone();
        glib::timeout_add_seconds_local_once(2, move || {
            eprintln!(
                "[gtk4][diag] pip enter: visible={:?}",
                state.root.visible_child_name()
            );
            state.toggle_pip();
            let probe = state.clone();
            glib::timeout_add_local_once(Duration::from_millis(900), move || {
                eprintln!(
                    "[gtk4][diag] pip entered: pip={} visible={:?} size={:?} root={}x{} scale={}",
                    probe.pip_window.borrow().is_some(),
                    probe.root.visible_child_name(),
                    probe
                        .pip_window
                        .borrow()
                        .as_ref()
                        .map(|window| (window.width(), window.height())),
                    probe.player_widget.root.width(),
                    probe.player_widget.root.height(),
                    probe.window.scale_factor(),
                );
                probe.player_widget.probe_frame();
            });
            let back = state.clone();
            glib::timeout_add_seconds_local_once(2, move || {
                eprintln!("[gtk4][diag] pip return");
                back.close_pip();
                let probe = back.clone();
                glib::timeout_add_local_once(Duration::from_millis(900), move || {
                    eprintln!(
                        "[gtk4][diag] pip returned: pip={} visible={:?} main={}x{} root={}x{}",
                        probe.pip_window.borrow().is_some(),
                        probe.root.visible_child_name(),
                        probe.window.width(),
                        probe.window.height(),
                        probe.player_widget.root.width(),
                        probe.player_widget.root.height(),
                    );
                    probe.player_widget.probe_frame();
                });
                let done = back.clone();
                glib::timeout_add_seconds_local_once(2, move || {
                    eprintln!("[gtk4][diag] pip test done");
                    done.close_player();
                    done.window.close();
                });
            });
        });
    }

    /// Moves the player into a small always-on-top window and back (same mpv session).
    fn toggle_pip(self: &Rc<Self>) {
        if self.pip_window.borrow().is_some() {
            self.close_pip();
            return;
        }
        let Some((lib, handle)) = self.attach_info.borrow().clone() else {
            return;
        };
        let video_track = selected_video_track(&self.session);
        self.player_widget.detach_mpv();
        // Park the page behind without the crossfade, then drop the player page through the
        // stack. A running transition snapshots the outgoing child, and unparenting the child
        // directly leaves the GtkStackPage registered: GTK then warns about a duplicate "player"
        // page and paints a child it no longer owns.
        self.switch_page_instantly("shell");
        self.detach_player_page();
        let window = gtk4::Window::builder()
            .title("Nuvio GTK4 — PiP")
            .transient_for(&self.window)
            .default_width(640)
            .default_height(360)
            .build();
        window.add_css_class("pip-window");
        window.set_child(Some(&self.player_widget.root));
        {
            let state = self.clone();
            window.connect_close_request(move |_| {
                let state = state.clone();
                glib::idle_add_local_once(move || state.close_pip());
                glib::Propagation::Stop
            });
        }
        window.present();
        {
            let session = self.session.clone();
            self.player_widget.attach_mpv(lib, handle, move || {
                restore_video_track(&session, video_track);
            });
        }
        self.player_widget.root.grab_focus();
        {
            // Capture phase: `p` must bring the player back even if the video surface has the
            // focus, and before the player's own shortcut handler runs.
            let state = self.clone();
            let keys = gtk4::EventControllerKey::new();
            keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
            keys.connect_key_pressed(move |_, key, _, _| {
                if matches!(key, gtk4::gdk::Key::p | gtk4::gdk::Key::P) {
                    // Destroying the window while it dispatches this key is not safe.
                    let state = state.clone();
                    glib::idle_add_local_once(move || state.close_pip());
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            window.add_controller(keys);
        }
        *self.pip_window.borrow_mut() = Some(window);
    }

    fn close_pip(self: &Rc<Self>) {
        let Some(window) = self.pip_window.borrow_mut().take() else {
            return;
        };
        let video_track = selected_video_track(&self.session);
        self.player_widget.detach_mpv();
        self.player_widget.root.unparent();
        window.destroy();
        // Let the PiP window's GL surface and frame clock finish tearing down before the GLArea
        // realizes again on the main window.
        let state = self.clone();
        glib::idle_add_local_once(move || state.restore_player_from_pip(video_track));
    }

    fn restore_player_from_pip(self: &Rc<Self>, video_track: Option<String>) {
        if self.pip_window.borrow().is_some() || self.player_widget.root.parent().is_some() {
            return;
        }
        self.root
            .add_named(&self.player_widget.root, Some("player"));
        // If the session was closed while the return was pending, stop at the parked page.
        let Some((lib, handle)) = self.attach_info.borrow().clone() else {
            return;
        };
        self.switch_page_instantly("player");
        let session = self.session.clone();
        self.player_widget.attach_mpv(lib, handle, move || {
            restore_video_track(&session, video_track);
        });
    }

    fn dismantle_pip(&self) {
        if let Some(window) = self.pip_window.borrow_mut().take() {
            self.player_widget.detach_mpv();
            self.player_widget.root.unparent();
            window.destroy();
            self.root
                .add_named(&self.player_widget.root, Some("player"));
        }
    }

    /// Switches the page stack without animating. The PiP reparent unparents and re-adds the
    /// player page; running a crossfade across that leaves a stale `GtkStackPage` behind (GTK
    /// then reports a duplicate "player" page and the window paints black).
    fn switch_page_instantly(&self, name: &str) {
        let previous = self.root.transition_type();
        self.root.set_transition_type(StackTransitionType::None);
        self.root.set_visible_child_name(name);
        self.root.set_transition_type(previous);
    }

    /// Removes the player page from the stack. `gtk_stack_remove` drops the page record as well as
    /// unparenting the child; a bare `unparent()` leaves the page (and its name) behind.
    fn detach_player_page(&self) {
        if self.player_widget.root.parent().is_some() {
            self.root.remove(&self.player_widget.root);
        }
    }

    fn close_player(&self) {
        {
            let _entered = self.core.runtime.enter();
            nuvio_app::services::servers::end_playback();
        }
        // Watch Party on dispose: pause the room if nobody else is watching this media,
        // then report browsing (the original's player dispose).
        {
            let party = self.core.party.clone();
            let key = self.current_party_key();
            let snapshot = self
                .last
                .borrow()
                .lock()
                .map(|snapshot| snapshot.clone())
                .unwrap_or_default();
            self.core.runtime.spawn(async move {
                let state = party.state().await;
                let Some(current) = state.party else { return };
                let Some(playback) = party.playback().await else {
                    return;
                };
                let others_watching = current.presence.values().any(|presence| {
                    presence.member_id != current.member_id
                        && presence.media_key.as_deref() == Some(current.media.key().as_str())
                        && presence.status
                            != nuvio_app::services::party::PartyMemberStatus::Browsing
                });
                if key.as_deref() == Some(current.media.key().as_str())
                    && !playback.paused
                    && !others_watching
                {
                    party.publish_playback(
                        true,
                        (snapshot.time_pos * 1000.0) as i64,
                        playback.rate,
                    );
                }
                party.set_local_status(
                    nuvio_app::services::party::PartyMemberStatus::Browsing,
                    None,
                    None,
                );
            });
        }
        if let Ok(mut active) = self.active_sync.lock() {
            *active = None;
        }
        if let Ok(mut check) = self.check_ahead.lock() {
            *check = None;
        }
        if let Ok(mut player) = self.sync_player.lock() {
            *player = None;
        }
        let _ = self.live_follow.borrow_mut().take();
        if let Some(id) = self.live_poll_source.borrow_mut().take() {
            id.remove();
        }
        *self.before_sync.borrow_mut() = None;
        *self.playing_entry.borrow_mut() = None;
        *self.playing_audio_url.borrow_mut() = None;
        self.playing_torrent.store(false, Ordering::Relaxed);
        self.dismantle_pip();
        if let Some(cancel) = self.ear_cancel.borrow_mut().take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.player_widget.set_sync_running(false);
        self.player_widget.clear_subtitle_menu();
        self.subtitle_searching.set(false);
        *self.subtitle_video.borrow_mut() = None;
        *self.subtitle_found.borrow_mut() = Vec::new();
        let snapshot = self
            .last
            .borrow()
            .lock()
            .ok()
            .map(|snapshot| snapshot.clone());
        self.core.progress.finish(snapshot.as_ref());
        self.core.clear_relay();
        *self.playing.borrow_mut() = None;
        // The render context must die before the mpv core.
        let before = process_rss_mb();
        self.player_widget.detach_mpv();
        let after_detach = process_rss_mb();
        let session = self
            .last
            .borrow()
            .lock()
            .ok()
            .map(|snapshot| snapshot.session)
            .unwrap_or(0);
        if let Some(player) = self.session.borrow_mut().take() {
            player.shutdown();
        }
        nuvio_app::p2p::on_player_closed(&self.core, session);
        *self.attach_info.borrow_mut() = None;
        // glibc keeps freed arenas mapped after the huge video buffers go away; return them so
        // repeated open/close cycles do not inflate RSS (M1 acceptance: +50 MB over 10 cycles).
        #[cfg(target_os = "linux")]
        unsafe {
            libc::malloc_trim(0);
        }
        if diag_enabled() {
            eprintln!(
                "[gtk4][diag] close: rss before={before}MB after_render_free={after_detach}MB after_mpv_free={}MB",
                process_rss_mb()
            );
        }
    }
}

fn request_snapshot(session: u64) -> PlayerSnapshot {
    PlayerSnapshot {
        session,
        sub_visible: true,
        speed: 1.0,
        ..Default::default()
    }
}

/// The video track mpv has selected right now (`None` while no video is active).
fn selected_video_track(session: &Rc<RefCell<Option<PlayerSession>>>) -> Option<String> {
    session
        .borrow()
        .as_ref()
        .and_then(|session| session.player().property("vid"))
        .filter(|id| id != "no")
}

/// Releasing the mpv render context for a GLArea reparent uninitializes the video output, and
/// mpv drops the video track with it (`vid=no`). Once the new render context is ready, select
/// the saved track again or the PiP window (and the player after returning) stays black.
fn restore_video_track(session: &Rc<RefCell<Option<PlayerSession>>>, track: Option<String>) {
    let Some(track) = track else {
        return;
    };
    let borrow = session.borrow();
    let Some(session) = borrow.as_ref() else {
        return;
    };
    if session.player().property("vid").as_deref() == Some("no") {
        session.send(PlayerCommand::SetVideoTrack { id: track });
    }
}

fn diag_enabled() -> bool {
    std::env::var_os("NUVIO_GTK_DIAG").is_some()
}

fn cycle_count() -> Option<u32> {
    std::env::var("NUVIO_GTK_CYCLES").ok()?.parse().ok()
}

#[cfg(target_os = "linux")]
fn process_fd_count() -> usize {
    std::fs::read_dir("/proc/self/fd")
        .map(|entries| entries.count())
        .unwrap_or(0)
}

#[cfg(not(target_os = "linux"))]
fn process_fd_count() -> usize {
    0
}

#[cfg(target_os = "linux")]
fn process_rss_mb() -> u64 {
    std::fs::read_to_string("/proc/self/statm")
        .ok()
        .and_then(|text| text.split_whitespace().nth(1)?.parse::<u64>().ok())
        .map(|pages| pages * 4096 / (1024 * 1024))
        .unwrap_or(0)
}

#[cfg(target_os = "macos")]
fn process_rss_mb() -> u64 {
    // SAFETY: getrusage writes into the provided struct; ru_maxrss is in bytes on macOS.
    unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, &mut usage) == 0 {
            (usage.ru_maxrss as u64) / (1024 * 1024)
        } else {
            0
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn process_rss_mb() -> u64 {
    0
}

fn format_clock(seconds: f64) -> String {
    let whole = seconds.max(0.0).floor() as i64;
    format!("{}:{:02}", whole / 60, whole % 60)
}

fn parse_clock(value: &str) -> Option<f64> {
    let value = value.trim().replace(',', ".");
    if value.is_empty() {
        return None;
    }
    if let Some((minutes, seconds)) = value.split_once(':') {
        let minutes: f64 = minutes.trim().parse().ok()?;
        let seconds: f64 = seconds.trim().parse().ok()?;
        if seconds < 0.0 || seconds >= 60.0 {
            return None;
        }
        Some(minutes * 60.0 + seconds)
    } else {
        value.parse::<f64>().ok().filter(|seconds| *seconds >= 0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::builtin_is_selected;

    fn track(id: i64, kind: &str, external: bool) -> nuvio_player::Track {
        nuvio_player::Track {
            id,
            kind: kind.to_string(),
            title: None,
            lang: None,
            codec: None,
            selected: false,
            external,
            default: false,
            forced: false,
        }
    }

    #[test]
    fn builtin_track_is_detected_and_external_is_not() {
        let tracks = vec![
            track(1, "audio", false),
            track(2, "sub", false),
            track(3, "sub", true),
        ];
        assert!(
            builtin_is_selected(Some("2"), &tracks),
            "embedded sub selected"
        );
        assert!(
            !builtin_is_selected(Some("3"), &tracks),
            "external sub selected"
        );
        assert!(
            !builtin_is_selected(Some("1"), &tracks),
            "audio track is not a subtitle"
        );
        assert!(!builtin_is_selected(Some("9"), &tracks), "unknown id");
        assert!(!builtin_is_selected(None, &tracks), "no subtitle selected");
        assert!(
            !builtin_is_selected(Some("sid1"), &tracks),
            "unparsable sid"
        );
    }
}
