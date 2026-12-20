//! Subtitle sync by ear (contributed by aelrased, pull request #6): for the subtitle menu's
//! "Sincronizar pelo áudio" button only, never on its own.
//!
//! Stretches of the film's sound from where the user is watching are decoded, two at a time, by
//! silent mpv cores (`ao=pcm`, 16 kHz mono, far faster than real time). The Silero voice detector
//! marks speech in each (the WebRTC detector in `nuvio_core::voice_activity` remains as its
//! fallback when the bundled Silero model cannot be read), and
//! `nuvio_core::autosync_audio::Listener` adds them up until the place of the subtitle file is
//! clear: the shift and, for a file made for another frame rate, the speed. Real films (speech
//! under music, dubs whose timing drifts a little) need a few stretches: it stops as soon as the
//! answer is clear, usually after 3 to 5.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use nuvio_core::autosync::SyncCue;
use nuvio_core::autosync_audio::{spoken_lines, AudioMatch, Heard, Listener};
#[cfg(test)]
use nuvio_core::autosync_audio::listen_at;
use nuvio_core::silero_vad;
use nuvio_core::voice_activity::detect_speech;

/// Where people speak in `pcm` (16 kHz mono, 16-bit), 10 ms at a time: by Silero when its
/// bundled model reads, otherwise by the WebRTC detector.
fn speech_in(pcm: &[i16]) -> Vec<u8> {
    silero_vad::detect_speech_bundled(pcm).unwrap_or_else(|| detect_speech(pcm))
}
use nuvio_player::mpv::{Mpv, MpvApi, MpvEventEndFile, MpvEventLogMessage, EVENT_END_FILE, EVENT_FILE_LOADED, EVENT_LOG_MESSAGE, EVENT_PLAYBACK_RESTART, EVENT_SHUTDOWN};

/// Length of one stretch (seconds), the most stretches heard, and how many are read at once.
const STRETCH_SECONDS: f64 = 30.0;
const MOST_STRETCHES: usize = 10;
const AT_ONCE: usize = 2;
/// One stretch that has not finished by then is left out.
const STRETCH_LIMIT: Duration = Duration::from_secs(30);
/// The whole search, whatever happens. (Each stretch's own limit is an idle limit in
/// `decode` — progress keeps it alive — this one only bounds the user's wait.)
const TOTAL_LIMIT: Duration = Duration::from_secs(180);

pub enum Outcome {
    Found(AudioMatch),
    /// Not enough speech heard, or nothing clear: nothing changes.
    NoMatch,
    Cancelled,
    /// No mpv library, or the video's sound could not be read at all (why, for the menu).
    Unavailable(String),
}

/// The decoded sound of one stretch, removed whatever happens.
struct TempFile(PathBuf);

impl TempFile {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        Self(std::env::temp_dir().join(format!("nuvio-ear-{}-{n}.pcm", std::process::id())))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Decodes one stretch and marks its speech, keeping the sound itself for Whisper.
/// `progress` gets 0..1 of the stretch as it is read.
fn hear_with_pcm(
    api: &Arc<MpvApi>,
    url: &str,
    headers: &[(String, String)],
    at: f64,
    length: f64,
    stop: &dyn Fn() -> bool,
    progress: &dyn Fn(f64),
) -> Result<(Heard, Vec<i16>), String> {
    let pcm = decode(api, url, headers, at, length, STRETCH_LIMIT, stop, progress)?;
    let heard = Heard { start: at, speech: speech_in(&pcm) };
    Ok((heard, pcm))
}

/// Decodes one stretch and marks its speech. `progress` gets 0..1 of the stretch as it is read.
fn hear(
    api: &Arc<MpvApi>,
    url: &str,
    headers: &[(String, String)],
    at: f64,
    length: f64,
    stop: &dyn Fn() -> bool,
    progress: &dyn Fn(f64),
) -> Result<Heard, String> {
    hear_with_pcm(api, url, headers, at, length, stop, progress).map(|(heard, _)| heard)
}

/// One stretch's sound and speech (for checking a followed map ahead as the film plays).
pub fn hear_stretch_speech(url: &str, headers: &[(String, String)], at: f64, length: f64, stop: &dyn Fn() -> bool) -> Option<Heard> {
    let api = nuvio_player::locate_libmpv().and_then(|lib| MpvApi::load(&lib).ok())?;
    hear(&api, url, headers, at, length, stop, &|_| {}).ok()
}

/// One stretch's speech and, when a Whisper engine is given, the words spoken in it.
pub fn hear_stretch_words(
    url: &str,
    headers: &[(String, String)],
    at: f64,
    length: f64,
    stop: &dyn Fn() -> bool,
    whisper: Option<&crate::whisper::WhisperEngine>,
) -> Option<(Heard, Option<nuvio_core::word_sync::HeardWords>)> {
    let api = nuvio_player::locate_libmpv().and_then(|lib| MpvApi::load(&lib).ok())?;
    hear_words_with(&api, url, headers, at, length, stop, whisper).ok()
}

fn hear_words_with(
    api: &Arc<MpvApi>,
    url: &str,
    headers: &[(String, String)],
    at: f64,
    length: f64,
    stop: &dyn Fn() -> bool,
    whisper: Option<&crate::whisper::WhisperEngine>,
) -> Result<(Heard, Option<nuvio_core::word_sync::HeardWords>), String> {
    let (heard, pcm) = hear_with_pcm(api, url, headers, at, length, stop, &|_| {})?;
    let words = whisper.and_then(|engine| {
        let floats: Vec<f32> = pcm.iter().map(|s| *s as f32 / 32768.0).collect();
        engine.hear(&floats, at, "auto", 0).map(|heard_words| nuvio_core::word_sync::HeardWords {
            start: at,
            end: at + pcm.len() as f64 / 16_000.0,
            words: heard_words.words,
            language: heard_words.language,
        })
    });
    Ok((heard, words))
}

/// The sound of one stretch: 16 kHz mono 16-bit samples. `Err` says why it could not be had
/// (shown to the user, so a failed recording is diagnosable). `limit` is an *idle* limit: a
/// stretch open/read that keeps making progress may take longer (a slow host serving a
/// high-bitrate stream needs it), one that stalls for `limit` does not.
fn decode(
    api: &Arc<MpvApi>,
    url: &str,
    headers: &[(String, String)],
    at: f64,
    length: f64,
    limit: Duration,
    stop: &dyn Fn() -> bool,
    progress: &dyn Fn(f64),
) -> Result<Vec<i16>, String> {
    let file = TempFile::new();
    let fail = |step: &str, error: String| -> String {
        eprintln!("[autosync] by ear at {at:.0} s: {step}: {error}");
        error
    };
    let core = Mpv::create(api.clone()).map_err(|e| fail("create", e.to_string()))?;
    let path = file.0.to_string_lossy().into_owned();
    let start = format!("{at:.3}");
    let end = format!("{:.3}", at + length);
    for (name, value) in [
        ("config", "no"),
        ("terminal", "no"),
        ("load-scripts", "no"),
        ("ytdl", "no"),
        ("input-default-bindings", "no"),
        ("audio-display", "no"),
        ("sub-auto", "no"),
        ("audio-file-auto", "no"),
        ("network-timeout", "15"),
        ("ao", "pcm"),
        ("ao-pcm-file", path.as_str()),
        ("ao-pcm-waveheader", "no"),
        ("vo", "null"),
        ("audio-format", "s16"),
        ("audio-samplerate", "16000"),
        ("audio-channels", "mono"),
        ("hr-seek", "yes"),
        ("vid", "no"),
        ("sid", "no"),
        ("mute", "no"),
        ("volume", "100"),
        ("start", start.as_str()),
        ("end", end.as_str()),
    ] {
        core.set_option(name, value).map_err(|e| fail(name, e.to_string()))?;
    }
    let fields: Vec<String> = headers
        .iter()
        .filter(|(name, value)| !name.is_empty() && !value.is_empty())
        .map(|(name, value)| format!("{name}: {value}"))
        .collect();
    if !fields.is_empty() {
        core.set_option_string_list("http-header-fields", &fields).map_err(|e| fail("http-header-fields", e.to_string()))?;
    }
    core.initialize().map_err(|e| fail("initialize", e.to_string()))?;
    let _ = core.request_log_messages("error");
    core.command(&["loadfile", url]).map_err(|e| fail("loadfile", e.to_string()))?;
    let started = Instant::now();
    let mut last_progress = Instant::now();
    let mut last_pos = f64::NEG_INFINITY;
    let mut finished = false;
    // The bar moves while the file opens and seeks too (a slow host can take a few seconds there):
    // opening is the first 25 % of this stretch, the sound read the rest.
    let mut stage = 0.0f64;
    while !finished {
        if stop() {
            let _ = core.command(&["stop"]);
            return Err(fail("decode", "cancelled".into()));
        }
        if last_progress.elapsed() > limit {
            let _ = core.command(&["stop"]);
            return Err(fail("decode", "too slow (no progress)".into()));
        }
        // SAFETY: only this thread waits on this handle, and the event (and what it points to) is
        // read before the next wait.
        let raw = unsafe { &*core.wait_event(0.1) };
        let event = raw.event_id;
        if event == EVENT_LOG_MESSAGE && !raw.data.is_null() {
            // SAFETY: a log event carries a `mpv_event_log_message` with C strings.
            let text = unsafe { std::ffi::CStr::from_ptr((*(raw.data as *const MpvEventLogMessage)).text) };
            eprintln!("[autosync] by ear at {at:.0} s: mpv: {}", text.to_string_lossy().trim());
        }
        if event == EVENT_SHUTDOWN {
            return Err(fail("decode", "mpv shut down".into()));
        }
        if event == EVENT_END_FILE {
            if !raw.data.is_null() {
                // SAFETY: an end-file event carries a `mpv_event_end_file`.
                let end = unsafe { &*(raw.data as *const MpvEventEndFile) };
                // Redirects are normal playback, not the end: an HLS master playlist (or any
                // playlist) makes mpv end this entry with REDIRECT and load the next. The
                // reason numbers moved between mpv versions (ERROR=3, REDIRECT=4, then
                // ERROR=4, REDIRECT=5), so decide by the error code instead: a real failure
                // carries one, a redirect carries none.
                let redirect = end.reason == 5 || (end.reason == 4 && end.error == 0);
                if end.error != 0 {
                    let _ = core.command(&["stop"]);
                    return Err(fail("open", format!("mpv error {} (reason {})", end.error, end.reason)));
                }
                if redirect {
                    stage = 0.0;
                    last_progress = Instant::now();
                    continue;
                }
            }
            finished = true;
            break;
        }
        if event == EVENT_FILE_LOADED {
            stage = stage.max(0.12);
            last_progress = Instant::now();
        } else if event == EVENT_PLAYBACK_RESTART {
            stage = stage.max(0.25);
            last_progress = Instant::now();
        }
        let waiting = 0.12 * (1.0 - (-started.elapsed().as_secs_f64() / 4.0).exp());
        let read = if stage >= 0.25 {
            match core.get_f64("time-pos") {
                Some(pos) => {
                    if pos > last_pos + 0.01 {
                        last_pos = pos;
                        last_progress = Instant::now();
                    }
                    ((pos - at) / length).clamp(0.0, 1.0)
                }
                None => 0.0,
            }
        } else {
            0.0
        };
        progress(if stage >= 0.25 { 0.25 + 0.75 * read } else { stage.max(waiting) });
    }
    let _ = core.command(&["stop"]);
    drop(core);
    progress(1.0);
    let bytes = std::fs::read(&file.0).map_err(|e| fail("decode", e.to_string()))?;
    if bytes.len() < 16_000 * 2 * 10 {
        return Err(fail("decode", format!("only {} bytes of sound", bytes.len()))); // under 10 s of sound
    }
    Ok(bytes.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]])).collect())
}

/// Where to listen: stretches one after another from just after `now` (what the user is about to
/// see), or before it when the film is nearly over.
fn stretches(duration: f64, now: f64) -> Vec<f64> {
    let first = (now + 3.0).max(0.0);
    let mut spots: Vec<f64> = (0..MOST_STRETCHES)
        .map(|k| first + k as f64 * STRETCH_SECONDS)
        .filter(|at| at + STRETCH_SECONDS <= duration - 2.0)
        .collect();
    let mut back = first - STRETCH_SECONDS;
    while spots.len() < MOST_STRETCHES && back >= 0.0 {
        spots.push(back);
        back -= STRETCH_SECONDS;
    }
    spots
}

/// Listens to the film and finds where `target` belongs. `progress` gets 0..1 now and then;
/// `cancel` stops everything (the decoders included).
pub fn sync_by_ear(
    url: &str,
    headers: &[(String, String)],
    target: &[SyncCue],
    duration: f64,
    now: f64,
    cancel: &AtomicBool,
    progress: &(dyn Fn(f64) + Sync),
) -> Outcome {
    let lines = spoken_lines(target);
    if lines.len() < 4 || duration <= 90.0 {
        return Outcome::NoMatch;
    }
    let Some(api) = nuvio_player::locate_libmpv().and_then(|lib| MpvApi::load(&lib).ok()) else {
        return Outcome::Unavailable("libmpv not found".into());
    };
    let spots = stretches(duration, now);
    if spots.is_empty() {
        return Outcome::NoMatch;
    }
    let done = AtomicBool::new(false);
    let stop = || done.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed);
    // The bar: each stretch is a share of the most that may be needed; it jumps to the end when the
    // answer comes early.
    let shares = Mutex::new(vec![0.0f64; spots.len()]);
    let report = |index: usize, share: f64| {
        let total = {
            let mut shares = shares.lock().expect("ear progress");
            shares[index] = shares[index].max(share);
            shares.iter().sum::<f64>() / shares.len() as f64
        };
        progress(total * 0.95);
    };
    let next = std::sync::atomic::AtomicUsize::new(0);
    let started = Instant::now();
    let (sender, receiver) = mpsc::channel::<Result<Heard, String>>();
    let (found, read, last_error) = std::thread::scope(|scope| {
        for _ in 0..AT_ONCE.min(spots.len()) {
            let sender = sender.clone();
            let (api, stop, report, next, spots) = (&api, &stop, &report, &next, &spots);
            scope.spawn(move || loop {
                if stop() {
                    break;
                }
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(at) = spots.get(index).copied() else { break };
                let heard = hear(api, url, headers, at, STRETCH_SECONDS, stop, &|share| report(index, share));
                if sender.send(heard).is_err() {
                    break;
                }
            });
        }
        drop(sender);
        let mut listener = Listener::new(lines.clone());
        let mut read = 0usize;
        let mut found = None;
        let mut last_error: Option<String> = None;
        loop {
            let left = TOTAL_LIMIT.saturating_sub(started.elapsed());
            match receiver.recv_timeout(left.min(Duration::from_millis(200))) {
                Ok(Ok(spot)) => {
                    read += 1;
                    if let Some(m) = listener.add(spot) {
                        found = Some(m);
                        break;
                    }
                }
                Ok(Err(error)) => {
                    last_error = Some(error);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if cancel.load(Ordering::Relaxed) || left.is_zero() {
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        // The rest stop now (the scope waits for their mpv cores to close).
        done.store(true, Ordering::Relaxed);
        eprintln!("[autosync] by ear: {read} stretches read from {now:.0} s; {}", listener.detail);
        (found, read, last_error)
    });
    if cancel.load(Ordering::Relaxed) {
        return Outcome::Cancelled;
    }
    progress(1.0);
    match found {
        Some(m) => Outcome::Found(m),
        None if read == 0 => Outcome::Unavailable(last_error.unwrap_or_else(|| "no sound could be read".into())),
        None => Outcome::NoMatch,
    }
}

/// A timing found by listening to stretches of the film (words first, then speech).
pub struct EarWordsFound {
    pub map: nuvio_core::sync_memory::SyncMap,
    /// What it was timed by: "the words spoken", "the words spoken, through a … file", "the dialogue".
    pub by: String,
    /// How many stretches agreed.
    pub places: usize,
    /// Another file (same language) fit when this one didn't; its URL.
    pub other_url: Option<String>,
}

pub enum EarWordsOutcome {
    Found(EarWordsFound),
    NoMatch,
    Cancelled,
    Unavailable(String),
}

fn primary2(lang: &str) -> String {
    lang.chars().filter(|c| c.is_ascii_alphabetic()).take(2).collect::<String>().to_ascii_lowercase()
}

/// Sync by ear over dialogue-rich stretches spread over the film, the way VyseTV's automatic
/// sync listens: Whisper's words first (pairs of words, then through a bridge file in the
/// film's language for a file in another), then mere speech. `bridges` are candidate files
/// in other languages (lang code, cues); `others` are same-language files to try when this
/// one fits nothing (url, cues). `progress` gets 0..1; `cancel` stops everything, decoders
/// and Whisper included.
pub fn sync_words_by_ear(
    url: &str,
    headers: &[(String, String)],
    target: &[SyncCue],
    target_lang: Option<&str>,
    duration: f64,
    now: f64,
    whisper: Option<&crate::whisper::WhisperEngine>,
    bridges: &[(String, Vec<SyncCue>)],
    others: &[(String, Vec<SyncCue>)],
    cancel: &AtomicBool,
    progress: &(dyn Fn(f64) + Sync),
) -> EarWordsOutcome {
    use nuvio_core::autosync_audio::{fit_to_speech, listen_at, spoken_lines};
    let lines = spoken_lines(target);
    if lines.len() < 4 || duration <= 90.0 {
        return EarWordsOutcome::NoMatch;
    }
    let Some(api) = nuvio_player::locate_libmpv().and_then(|lib| MpvApi::load(&lib).ok()) else {
        return EarWordsOutcome::Unavailable("libmpv not found".into());
    };
    let spots = listen_at(&lines, duration, now, 4, 45.0);
    if spots.is_empty() {
        return EarWordsOutcome::NoMatch;
    }
    let stop = || cancel.load(Ordering::Relaxed);
    let mut engine = whisper;
    let mut foreign = 0usize;
    let file_langs: Vec<String> = {
        let mut langs: Vec<String> = Vec::new();
        if let Some(lang) = target_lang {
            langs.push(primary2(lang));
        }
        for (lang, _) in bridges {
            langs.push(primary2(lang));
        }
        langs
    };
    let (mut heard, mut said): (Vec<Heard>, Vec<nuvio_core::word_sync::HeardWords>) = (Vec::new(), Vec::new());
    let mut last_error: Option<String> = None;
    for (k, &at) in spots.iter().enumerate() {
        if stop() {
            if let Some(engine) = whisper {
                engine.abort();
            }
            return EarWordsOutcome::Cancelled;
        }
        progress(k as f64 / spots.len() as f64);
        let (h, words) = match hear_words_with(&api, url, headers, at, 45.0, &stop, engine) {
            Ok(pair) => pair,
            Err(error) => {
                last_error = Some(error);
                continue;
            }
        };
        if stop() {
            if let Some(engine) = whisper {
                engine.abort();
            }
            return EarWordsOutcome::Cancelled;
        }
        eprintln!(
            "[autosync] by ear at {at:.0}s: {}% speech{}",
            (h.speech.iter().filter(|x| **x == 1).count() * 100).checked_div(h.speech.len().max(1)).unwrap_or(0),
            words.as_ref().map(|w| format!(", {} words ({})", w.words.len(), w.language)).unwrap_or_default()
        );
        heard.push(h);
        if let Some(words) = &words {
            // A dub with no file in its language: Whisper has nothing to add (and works hard
            // on it), so the rest is heard for speech only.
            if engine.is_some() && words.language.len() >= 2 && !file_langs.contains(&primary2(&words.language)) {
                foreign += 1;
                if foreign >= 2 {
                    engine = None;
                }
            }
            said.push(words.clone());
        }
        if heard.len() < 2 || (k != 1 && k != spots.len() - 1) {
            continue;
        }
        if said.len() >= 2 {
            let v = nuvio_core::word_sync::fit_to_words(&said, target);
            eprintln!("[autosync] by the words: {:?} {}", v.kind, v.why);
            if v.kind == nuvio_core::autosync_map::AutoSyncKind::Fits {
                return EarWordsOutcome::Found(EarWordsFound { map: v.map.unwrap(), by: "the words spoken".into(), places: said.len(), other_url: None });
            }
            // A file in another language than the film's: through one in the film's language.
            let spoken_lang = said.iter().filter_map(|w| (w.language.len() >= 2).then(|| primary2(&w.language))).max_by_key(|lang| said.iter().filter(|w| primary2(&w.language) == *lang).count());
            if let Some(spoken_lang) = spoken_lang {
                let mut tried = 0;
                for (lang, bridge) in bridges {
                    if primary2(lang) != spoken_lang || tried >= 3 {
                        continue;
                    }
                    tried += 1;
                    let v = nuvio_core::word_sync::fit_through_bridge(&said, bridge, target);
                    eprintln!("[autosync] through a {lang} file: {:?} {}", v.kind, v.why);
                    if v.kind == nuvio_core::autosync_map::AutoSyncKind::Fits {
                        return EarWordsOutcome::Found(EarWordsFound {
                            map: v.map.unwrap(),
                            by: format!("the words spoken, through a {lang} file"),
                            places: said.len(),
                            other_url: None,
                        });
                    }
                }
            }
        }
        if let Some(found) = fit_to_speech(&heard, &lines) {
            eprintln!("[autosync] by ear: shift {:.2}s scale {:.5} score {:.3}", found.shift, found.scale, found.score);
            return EarWordsOutcome::Found(EarWordsFound {
                map: nuvio_core::sync_memory::SyncMap::single(found.scale, found.shift),
                by: "the dialogue".into(),
                places: found.agree.max(1),
                other_url: None,
            });
        }
    }
    if cancel.load(Ordering::Relaxed) {
        return EarWordsOutcome::Cancelled;
    }
    // This file fits nothing heard: the other files in its language are timed against the
    // same stretches, nothing more listened to.
    if !heard.is_empty() {
        for (other_url, other_cues) in others.iter().take(5) {
            if other_cues.len() < 50 {
                continue;
            }
            if said.len() >= 2 {
                let v = nuvio_core::word_sync::fit_to_words(&said, other_cues);
                if v.kind == nuvio_core::autosync_map::AutoSyncKind::Fits {
                    eprintln!("[autosync] another file ({other_url}) by the words: {}", v.why);
                    return EarWordsOutcome::Found(EarWordsFound { map: v.map.unwrap(), by: "the words spoken".into(), places: said.len(), other_url: Some(other_url.clone()) });
                }
            }
            if let Some(found) = fit_to_speech(&heard, &spoken_lines(other_cues)) {
                eprintln!("[autosync] another file ({other_url}) by the dialogue: shift {:.2}s", found.shift);
                return EarWordsOutcome::Found(EarWordsFound {
                    map: nuvio_core::sync_memory::SyncMap::single(found.scale, found.shift),
                    by: "the dialogue".into(),
                    places: found.agree.max(1),
                    other_url: Some(other_url.clone()),
                });
            }
            if cancel.load(Ordering::Relaxed) {
                return EarWordsOutcome::Cancelled;
            }
        }
    }
    if heard.is_empty() {
        EarWordsOutcome::Unavailable(last_error.unwrap_or_else(|| "no sound could be read".into()))
    } else {
        EarWordsOutcome::NoMatch
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILM: &str = "http://127.0.0.1:39601/film.wav";
    const DURATION: f64 = 720.0;

    fn cues(name: &str) -> Vec<SyncCue> {
        let dir = std::env::var("NUVIO_EAR_DIR").expect("NUVIO_EAR_DIR");
        let path = std::path::Path::new(&dir).join(name);
        nuvio_core::autosync::parse_cues(&std::fs::read_to_string(&path).unwrap(), &path.to_string_lossy())
    }

    fn run(name: &str, cancel_after: Option<Duration>) -> (Outcome, Duration, usize) {
        run_at(FILM, name, cancel_after)
    }

    fn run_at(film: &str, name: &str, cancel_after: Option<Duration>) -> (Outcome, Duration, usize) {
        run_film(film, DURATION, name, cancel_after)
    }

    fn run_film(film: &str, duration: f64, name: &str, cancel_after: Option<Duration>) -> (Outcome, Duration, usize) {
        let target = cues(name);
        let cancel = AtomicBool::new(false);
        let reports = std::sync::atomic::AtomicUsize::new(0);
        let started = Instant::now();
        let outcome = std::thread::scope(|scope| {
            if let Some(after) = cancel_after {
                let cancel = &cancel;
                scope.spawn(move || {
                    std::thread::sleep(after);
                    cancel.store(true, Ordering::Relaxed);
                });
            }
            sync_by_ear(film, &[], &target, duration, 30.0, &cancel, &|_| {
                reports.fetch_add(1, Ordering::Relaxed);
            })
        });
        (outcome, started.elapsed(), reports.load(Ordering::Relaxed))
    }

    /// A 16 kHz mono WAV of tones, `seconds` long.
    fn tone_wav(seconds: usize) -> Vec<u8> {
        let rate = 16_000u32;
        let data_len = seconds * rate as usize * 2;
        let mut out = Vec::with_capacity(44 + data_len);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&((36 + data_len) as u32).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * 2).to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data_len as u32).to_le_bytes());
        for i in 0..seconds * rate as usize {
            let t = i as f64 / rate as f64;
            let v = (12_000.0 * (2.0 * std::f64::consts::PI * 440.0 * t).sin()) as i16;
            out.extend_from_slice(&v.to_le_bytes());
        }
        out
    }

    /// Serves the WAV directly (`/film.wav`, with ranges), through a 302 (`/redir.wav`), and
    /// through an .m3u playlist (`/list.m3u`) whose entry mpv opens by redirecting — as an
    /// HLS master playlist does.
    fn serve_wav() -> String {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;
        let wav = Arc::new(tone_wav(60));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        let thread_base = base.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let wav = wav.clone();
                let base = thread_base.clone();
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut first = String::new();
                    if reader.read_line(&mut first).unwrap_or(0) == 0 {
                        return;
                    }
                    let path = first.split_whitespace().nth(1).unwrap_or_default().to_string();
                    let mut range: Option<(u64, u64)> = None;
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                            break;
                        }
                        if let Some(v) = line.to_ascii_lowercase().strip_prefix("range: bytes=").map(str::to_string) {
                            if let Some((a, b)) = v.trim().split_once('-') {
                                range = Some((a.parse().unwrap_or(0), b.trim().parse().unwrap_or(u64::MAX)));
                            }
                        }
                    }
                    let mut out = stream;
                    if path.starts_with("/redir") {
                        let _ = out.write_all(format!("HTTP/1.1 302 Found\r\nLocation: {base}/film.wav\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes());
                    } else if path.starts_with("/list") {
                        let body = format!("#EXTM3U\n#EXTINF:60,\n{base}/film.wav\n");
                        let _ = out.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: audio/x-mpegurl\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
                    } else {
                        let len = wav.len() as u64;
                        let (start, end, status) = match range {
                            Some((a, b)) => (a.min(len), b.min(len - 1), "206 Partial Content"),
                            None => (0, len - 1, "200 OK"),
                        };
                        let body = &wav[start as usize..=end as usize];
                        let _ = out.write_all(
                            format!(
                                "HTTP/1.1 {status}\r\nContent-Type: audio/wav\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{len}\r\nConnection: close\r\n\r\n",
                                body.len()
                            )
                            .as_bytes(),
                        );
                        let _ = out.write_all(body);
                    }
                });
            }
        });
        base
    }

    /// Regression: decoding a stretch must work for a plain file and for the redirecting
    /// forms real streams come in (302 and playlist/HLS masters). Skipped where libmpv is
    /// absent (set `NUVIO_LIBMPV` to run it).
    #[test]
    fn decode_reads_sound_direct_and_through_redirects() {
        let Some(lib) = nuvio_player::locate_libmpv() else { return };
        let Ok(api) = MpvApi::load(&lib) else { return };
        let base = serve_wav();
        eprintln!("[ear-test] libmpv at {}", lib.display());
        for url in [format!("{base}/film.wav"), format!("{base}/redir.wav"), format!("{base}/list.m3u")] {
            let pcm = decode(&api, &url, &[], 10.0, 30.0, Duration::from_secs(60), &|| false, &|_| {}).unwrap_or_else(|error| panic!("decode failed for {url}: {error}"));
            eprintln!("[ear-test] {url}: {} samples", pcm.len());
            assert!(pcm.len() >= 16_000 * 25, "{url}: {} samples", pcm.len());
        }
    }

    #[test]
    #[ignore]
    fn finds_a_plain_delay() {
        let (outcome, took, reports) = run("shift.srt", None);
        let Outcome::Found(m) = outcome else { panic!("no match") };
        eprintln!("shift: {:.3} s, scale {:.5}, score {:.3}, {took:?}, {reports} progress reports", m.shift, m.scale, m.score);
        assert_eq!(m.scale, 1.0);
        assert!((m.shift - 2.4).abs() < 0.15, "shift {}", m.shift);
        assert!(took < Duration::from_secs(20), "took {took:?}");
        assert!(reports > 3);
    }

    #[test]
    #[ignore]
    fn finds_another_frame_rate() {
        let (outcome, took, _) = run("rate.srt", None);
        let Outcome::Found(m) = outcome else { panic!("no match") };
        eprintln!("rate: {:.3} s, scale {:.5}, score {:.3}, {took:?}", m.shift, m.scale, m.score);
        assert!((m.scale - 25.0 / 23.976).abs() < 1e-6, "scale {}", m.scale);
        assert!((m.shift + 1.5).abs() < 0.15, "shift {}", m.shift);
    }

    /// A real episode on disk (`NUVIO_EAR_FILE`, `NUVIO_EAR_REAL_SRT`), started from two places where
    /// its true delay was measured over two-minute windows (`NUVIO_EAR_EXPECT` = "900:-2.2,1500:-3.0").
    #[test]
    #[ignore]
    fn real_episode() {
        let file = std::env::var("NUVIO_EAR_FILE").unwrap();
        let srt = std::env::var("NUVIO_EAR_REAL_SRT").unwrap();
        let target = nuvio_core::autosync::parse_cues(&std::fs::read_to_string(&srt).unwrap(), &srt);
        for case in std::env::var("NUVIO_EAR_EXPECT").unwrap().split(',') {
            let (now, expect) = case.split_once(':').unwrap();
            let (now, expect): (f64, f64) = (now.parse().unwrap(), expect.parse().unwrap());
            let t = Instant::now();
            let outcome = sync_by_ear(&file, &[], &target, 2524.0, now, &AtomicBool::new(false), &|_| {});
            let Outcome::Found(m) = outcome else { panic!("no match from {now} s ({:?})", t.elapsed()) };
            eprintln!("real from {now} s: {:.2} s (expected {expect}), scale {:.5}, score {:.3}, {} stretches, {:?}", m.shift, m.scale, m.score, m.agree, t.elapsed());
            assert_eq!(m.scale, 1.0);
            assert!((m.shift - expect).abs() <= 0.6, "shift {} expected {expect}", m.shift);
        }
    }

    /// Speech over music and effects, with the subtitle of another release.
    #[test]
    #[ignore]
    fn film_like_sound_and_subtitle() {
        let (outcome, took, _) = run_film("http://127.0.0.1:39601/film2.wav", 900.0, "real.srt", None);
        let Outcome::Found(m) = outcome else { panic!("no match ({took:?})") };
        eprintln!("film2: {:.3} s, scale {:.5}, score {:.3}, {took:?}", m.shift, m.scale, m.score);
        assert_eq!(m.scale, 1.0);
        assert!((m.shift - 3.1).abs() <= 0.5, "shift {}", m.shift);
    }

    #[test]
    #[ignore]
    fn film_like_sound_and_another_frame_rate() {
        let (outcome, took, _) = run_film("http://127.0.0.1:39601/film2.wav", 900.0, "real_rate.srt", None);
        let Outcome::Found(m) = outcome else { panic!("no match ({took:?})") };
        eprintln!("film2 rate: {:.3} s, scale {:.5}, score {:.3}, {took:?}", m.shift, m.scale, m.score);
        assert!((m.scale - 25.0 / 23.976).abs() < 1e-6, "scale {}", m.scale);
        assert!((m.shift + 0.8).abs() <= 0.5, "shift {}", m.shift);
    }

    /// Saves the sound of a few stretches of a real stream once (`NUVIO_EAR_URL`, the subtitle in
    /// `NUVIO_EAR_DIR/real-film.srt`), so the sync can be studied offline without asking the host
    /// again: `stretch-<seconds>.pcm` in `NUVIO_EAR_DIR`.
    #[test]
    #[ignore]
    fn dump_real_stretches() {
        let url = std::env::var("NUVIO_EAR_URL").expect("NUVIO_EAR_URL");
        let duration: f64 = std::env::var("NUVIO_EAR_DURATION").expect("NUVIO_EAR_DURATION").parse().unwrap();
        let dir = std::path::PathBuf::from(std::env::var("NUVIO_EAR_DIR").unwrap());
        let lines = spoken_lines(&cues("real-film.srt"));
        let count: usize = std::env::var("NUVIO_EAR_COUNT").ok().and_then(|c| c.parse().ok()).unwrap_or(6);
        let spots = listen_at(&lines, duration, 600.0, count, 30.0);
        let api = MpvApi::load(&nuvio_player::locate_libmpv().unwrap()).unwrap();
        let started = Instant::now();
        std::thread::scope(|scope| {
            for at in spots.iter().copied() {
                let (api, dir, url) = (&api, &dir, &url);
                scope.spawn(move || {
                    let t = Instant::now();
                    let pcm = decode(api, url, &[], at, 30.0, STRETCH_LIMIT, &|| false, &|_| {});
                    match pcm {
                        Ok(pcm) => {
                            let bytes: Vec<u8> = pcm.iter().flat_map(|x| x.to_le_bytes()).collect();
                            std::fs::write(dir.join(format!("stretch-{at:.1}.pcm")), bytes).unwrap();
                            eprintln!("stretch {at:.1}: {} s in {:?}", pcm.len() / 16_000, t.elapsed());
                        }
                        Err(error) => eprintln!("stretch {at:.1}: failed ({error}) after {:?}", t.elapsed()),
                    }
                });
            }
        });
        eprintln!("all in {:?}", started.elapsed());
    }

    /// The whole sound of a local file (`NUVIO_EAR_FILE`) to `NUVIO_EAR_DIR/whole.pcm`.
    #[test]
    #[ignore]
    fn dump_whole_file() {
        let file = std::env::var("NUVIO_EAR_FILE").unwrap();
        let dir = std::path::PathBuf::from(std::env::var("NUVIO_EAR_DIR").unwrap());
        let api = MpvApi::load(&nuvio_player::locate_libmpv().unwrap()).unwrap();
        let t = Instant::now();
        let pcm = decode(&api, &file, &[], 0.0, 1.0e6, Duration::from_secs(600), &|| false, &|_| {}).expect("decoded");
        let bytes: Vec<u8> = pcm.iter().flat_map(|x| x.to_le_bytes()).collect();
        std::fs::write(dir.join("whole.pcm"), bytes).unwrap();
        eprintln!("whole: {} s of sound in {:?}", pcm.len() / 16_000, t.elapsed());
    }

    /// The voice detector's flags for `NUVIO_EAR_DIR/whole.pcm` (one byte per 10 ms) to `whole.vad`.
    #[test]
    #[ignore]
    fn dump_whole_speech_flags() {
        let dir = std::path::PathBuf::from(std::env::var("NUVIO_EAR_DIR").unwrap());
        let bytes = std::fs::read(dir.join("whole.pcm")).unwrap();
        let pcm: Vec<i16> = bytes.chunks_exact(2).map(|p| i16::from_le_bytes([p[0], p[1]])).collect();
        std::fs::write(dir.join("whole.vad"), speech_in(&pcm)).unwrap();
    }

    #[test]
    fn speech_in_marks_one_flag_per_10ms_and_silence_is_not_speech() {
        let flags = speech_in(&vec![0i16; 16_000]);
        assert_eq!(flags.len(), 100);
        assert!(flags.iter().all(|f| *f == 0));
    }

    #[test]
    #[ignore]
    fn leaves_a_subtitle_that_does_not_belong() {
        let (outcome, took, _) = run("other.srt", None);
        if let Outcome::Found(m) = &outcome { eprintln!("other FOUND: {:.2} s scale {:.5} score {:.3} elsewhere {:.3} n {}", m.shift, m.scale, m.score, m.elsewhere, m.agree); }
        eprintln!("other: {took:?}");
        assert!(matches!(outcome, Outcome::NoMatch));
    }

    #[test]
    #[ignore]
    fn stops_when_cancelled() {
        // A slow host (128 KiB/s): the decoders are still reading when the user cancels.
        let (outcome, took, _) = run_at("http://127.0.0.1:39601/slow/film.wav", "shift.srt", Some(Duration::from_millis(1500)));
        eprintln!("cancel: {took:?}");
        assert!(matches!(outcome, Outcome::Cancelled));
        assert!(took < Duration::from_secs(3), "took {took:?}");
        let left: Vec<_> = std::fs::read_dir(std::env::temp_dir())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(&format!("nuvio-ear-{}-", std::process::id())))
            .collect();
        assert!(left.is_empty(), "temporary files left: {}", left.len());
    }

    /// mpv shows a line at film time = file time x `sub-speed` + `sub-delay`, as applied.
    #[test]
    #[ignore]
    fn mpv_applies_speed_and_delay_as_found() {
        let lib = nuvio_player::locate_libmpv().expect("libmpv");
        let api = MpvApi::load(&lib).unwrap();
        let core = Mpv::create(api).unwrap();
        for (k, v) in [("config", "no"), ("terminal", "no"), ("vo", "null"), ("ao", "null"), ("pause", "yes"), ("force-window", "no")] {
            core.set_option(k, v).unwrap();
        }
        core.initialize().unwrap();
        core.command(&["loadfile", FILM]).unwrap();
        let wait = |cond: &dyn Fn() -> bool| {
            let t = Instant::now();
            while !cond() && t.elapsed() < Duration::from_secs(10) {
                // SAFETY: only this thread waits on this handle.
                unsafe { core.wait_event(0.05) };
            }
        };
        wait(&|| core.get_f64("duration").is_some());
        let dir = std::env::var("NUVIO_EAR_DIR").unwrap();
        let srt = std::path::Path::new(&dir).join("rate.srt");
        core.command(&["sub-add", &srt.to_string_lossy(), "select"]).unwrap();
        let scale = 25.0 / 23.976;
        core.set_property_f64("sub-speed", scale).unwrap();
        core.set_property_f64("sub-delay", -1.5).unwrap();
        // A late line, where a delay alone would be ~25 s off.
        let late = cues("rate.srt").into_iter().rev().nth(3).unwrap();
        let film = late.start_ms as f64 / 1000.0 * scale - 1.5 + 0.3;
        core.command(&["seek", &format!("{film:.3}"), "absolute+exact"]).unwrap();
        wait(&|| core.get_string("sub-text").is_some_and(|t| !t.is_empty()));
        assert_eq!(core.get_string("sub-text").as_deref(), Some(late.text.as_str()));
    }

    /// Sync by the words spoken, end to end on real speech: `NUVIO_EAR_FILE` is a media file
    /// whose speech burst (the JFK sample) starts at 5 s; `NUVIO_WHISPER_MODEL` a Tiny ggml
    /// model and `NUVIO_WHISPER_LIB` the bridge library its loader picks up from the
    /// environment. The cues carry the burst's sentences shifted +2.5 s, so the recovered
    /// shift must be about -2.5 s.
    #[test]
    #[ignore]
    fn sync_by_words_on_real_speech() {
        let (Ok(file), Ok(model)) = (std::env::var("NUVIO_EAR_FILE"), std::env::var("NUVIO_WHISPER_MODEL")) else { return };
        let engine = crate::whisper::WhisperEngine::open(std::path::Path::new(&model), &crate::whisper::WhisperModel::TINY).expect("engine opens");
        let (heard, words) = hear_stretch_words(&file, &[], 0.0, 30.0, &|| false, Some(&engine)).expect("hear stretch");
        let words = words.expect("words heard");
        for spoken in &words.words {
            eprintln!("[words-test] {:.2} {}", spoken.start, spoken.text);
        }
        eprintln!("[words-test] speech flags: {} of {} set", heard.speech.iter().filter(|&&flag| flag != 0).count(), heard.speech.len());
        let cue = |start: f64, end: f64, text: &str| SyncCue {
            start_ms: ((start + 2.5) * 1000.0) as i64,
            end_ms: ((end + 2.5) * 1000.0) as i64,
            text: text.to_string(),
        };
        let cues = vec![
            cue(5.3, 7.6, "And so, my fellow Americans"),
            cue(8.8, 13.5, "ask not what your country can do for you"),
            cue(13.6, 15.8, "ask what you can do for your country"),
        ];
        let shift = nuvio_core::word_sync::check_words(&words, &cues, &nuvio_core::sync_memory::SyncMap::single(1.0, 0.0)).expect("words fit");
        eprintln!("[words-test] recovered shift {shift:.2} s (expected about -2.5)");
        assert!((-3.2..=-1.8).contains(&shift), "shift {shift}");
    }

    /// Sync by ear, end to end on real speech: `NUVIO_EAR_FILE` (a >90 s file of speech
    /// bursts), `NUVIO_EAR_SRT` (the same sentences shifted +2.4 s) and `NUVIO_EAR_DURATION`
    /// in seconds. The found shift's magnitude must be about 2.4 s at scale 1.
    #[test]
    #[ignore]
    fn sync_by_ear_on_real_speech() {
        let (Ok(file), Ok(srt)) = (std::env::var("NUVIO_EAR_FILE"), std::env::var("NUVIO_EAR_SRT")) else { return };
        let duration: f64 = std::env::var("NUVIO_EAR_DURATION").ok().and_then(|value| value.parse().ok()).unwrap_or(320.0);
        let target = nuvio_core::autosync::parse_cues(&std::fs::read_to_string(&srt).unwrap(), &srt);
        let started = Instant::now();
        let outcome = sync_by_ear(&file, &[], &target, duration, 0.0, &AtomicBool::new(false), &|value| {
            eprintln!("[ear-test] progress {value:.2}");
        });
        let Outcome::Found(found) = outcome else { panic!("no match ({:?})", started.elapsed()) };
        eprintln!("[ear-test] shift {:.3} s, scale {:.5}, score {:.3}, agree {}, {:?}", found.shift, found.scale, found.score, found.agree, started.elapsed());
        assert_eq!(found.scale, 1.0);
        assert!((found.shift.abs() - 2.4).abs() < 0.6, "shift {}", found.shift);
    }
}
