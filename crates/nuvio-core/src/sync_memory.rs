//! Timings the automatic subtitle sync found, remembered on this device, and the
//! [`SyncMap`] that expresses them.
//!
//! A [`SyncMap`] says where a subtitle file's lines belong in the film, part by part: from a
//! part's start (film seconds) until the next part, a line of the file at `c` belongs at
//! `c × speed + shift`. A single constant shift is the one-part case; several parts cover a
//! scene one release has and the other hasn't, or a file that slowly slides off.
//!
//! [`SyncMemory`] keeps the most recent [`MAX_MEMORY`] timings per video-and-file key (the
//! title/episode, the release, the stream's length and the subtitle file itself) in a
//! device-local document — never synced to the account, exactly like VyseTV's
//! `device.subs.syncMemory`. A video opened again with the same file is in time at once; a
//! timing the user undid, or asked to be found again, is forgotten and never recalled.
//!
//! This ports the ideas (and thresholds) of VyseTV's `auto_sync.dart` (`SyncMap`) and
//! `sync_memory.dart` (`SyncMemory`); the storage lives in `nuvio_store::AppStore`, which
//! both shells share, so a timing found by one app is recalled by the other.

use serde::{Deserialize, Serialize};
use std::fmt;

/// How many timings are remembered; the oldest go first.
pub const MAX_MEMORY: usize = 300;

/// One part of a [`SyncMap`]: from `from_secs` of film time on, a file line at `c` belongs
/// at `c × speed + shift_secs`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SyncPart {
    pub from_secs: f64,
    pub speed: f64,
    pub shift_secs: f64,
}

/// Where a subtitle file's lines belong in the film, part by part.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncMap {
    parts: Vec<SyncPart>,
}

impl SyncMap {
    /// A map from validated parts (sorted by `from_secs` here; −∞ becomes the far-past
    /// sentinel −1e9, as in VyseTV, so the map stays JSON-serializable). `None` when empty
    /// or any value is not finite, or a speed is not positive.
    pub fn from_parts(mut parts: Vec<SyncPart>) -> Option<Self> {
        for part in &mut parts {
            if part.from_secs == f64::NEG_INFINITY {
                part.from_secs = -1e9;
            }
        }
        if parts.is_empty() || parts.iter().any(|p| !p.from_secs.is_finite() || !p.speed.is_finite() || !p.shift_secs.is_finite() || p.speed <= 0.0) {
            return None;
        }
        parts.sort_by(|a, b| a.from_secs.total_cmp(&b.from_secs));
        Some(Self { parts })
    }

    /// One speed and shift for the whole film (`from_secs` = −1e9: also covers what precedes).
    pub fn single(speed: f64, shift_secs: f64) -> Self {
        Self { parts: vec![SyncPart { from_secs: -1e9, speed, shift_secs }] }
    }

    pub fn parts(&self) -> &[SyncPart] {
        &self.parts
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    /// The speed and shift of the part the film is in at `t`.
    pub fn part_at(&self, t: f64) -> (f64, f64) {
        let mut part = self.parts.first().copied().unwrap_or(SyncPart { from_secs: 0.0, speed: 1.0, shift_secs: 0.0 });
        for q in &self.parts {
            if q.from_secs > t {
                break;
            }
            part = *q;
        }
        (part.speed, part.shift_secs)
    }

    /// What the file is to be delayed by while the film is at `t` (a player's subtitle
    /// delay): the line showing then is the file's at `c`, with `c × speed + shift = t`.
    pub fn delay_at(&self, t: f64) -> f64 {
        let (speed, shift) = self.part_at(t);
        t - (t - shift) / speed
    }

    /// Where the line of the file at `c` (the file's seconds) belongs in the film.
    pub fn film_at(&self, c: f64) -> f64 {
        let Some(first) = self.parts.first() else { return c };
        let mut at = c * first.speed + first.shift_secs;
        for part in &self.parts {
            if c * part.speed + part.shift_secs >= part.from_secs {
                at = c * part.speed + part.shift_secs;
            }
        }
        at
    }

    /// This map with a new part from `from` on (film seconds): the parts after it go, as they
    /// were only guessed from what came before.
    pub fn from(&self, from: f64, speed: f64, shift_secs: f64) -> Self {
        let mut parts: Vec<SyncPart> = self.parts.iter().copied().filter(|q| q.from_secs < from).collect();
        parts.push(SyncPart { from_secs: from, speed, shift_secs });
        Self { parts }
    }

    /// One shift for the whole film, at the file's own speed.
    pub fn simple(&self) -> bool {
        self.parts.len() == 1 && self.parts.first().is_some_and(|p| p.speed == 1.0)
    }

    /// The one part of a single-part map, if it is one.
    pub fn single_part(&self) -> Option<SyncPart> {
        (self.parts.len() == 1).then(|| self.parts[0])
    }

    /// `(speed, shift_secs)` of a single-part map, if it is one.
    pub fn as_single(&self) -> Option<(f64, f64)> {
        self.single_part().map(|p| (p.speed, p.shift_secs))
    }
}

impl fmt::Display for SyncMap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let parts: Vec<String> = self
            .parts
            .iter()
            .map(|p| {
                let mut s = String::new();
                if p.from_secs > -1e8 {
                    s.push_str(&format!("from {}s ", p.from_secs.round()));
                }
                if p.speed != 1.0 {
                    s.push_str(&format!("{:.5}x ", p.speed));
                }
                if p.shift_secs >= 0.0 {
                    s.push('+');
                }
                s.push_str(&format!("{:.2}s", p.shift_secs));
                s
            })
            .collect();
        write!(f, "{}", parts.join(", "))
    }
}

/// What a remembered timing was found by ("the video's own subtitles", "the dialogue", …).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncMemoryEntry {
    pub map: SyncMap,
    pub by: String,
}

/// Timings found by the automatic sync, remembered on this device (oldest entry first).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SyncMemory {
    #[serde(default)]
    entries: Vec<(String, SyncMemoryEntry)>,
}

impl SyncMemory {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The timing remembered for `key`, and what it was found by.
    pub fn recall(&self, key: &str) -> Option<&SyncMemoryEntry> {
        self.entries.iter().rev().find(|(k, _)| k == key).map(|(_, e)| e)
    }

    /// A timing you undid, or asked to be found again: never recalled. Returns whether one
    /// was there.
    pub fn forget(&mut self, key: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|(k, _)| k != key);
        self.entries.len() != before
    }

    /// Remembers `map` for `key` as the newest entry, dropping the oldest past [`MAX_MEMORY`].
    pub fn remember(&mut self, key: impl Into<String>, map: SyncMap, by: impl Into<String>) {
        let key = key.into();
        self.entries.retain(|(k, _)| *k != key);
        self.entries.push((key, SyncMemoryEntry { map, by: by.into() }));
        while self.entries.len() > MAX_MEMORY {
            self.entries.remove(0);
        }
    }
}

/// What following a multi-part [`SyncMap`] decided on one position tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncTick {
    /// Nothing to change.
    Keep,
    /// Set the subtitle delay to this many milliseconds.
    Apply(i64),
    /// The viewer set the delay (or speed) by hand: stop following (and forget the timing).
    ManualOverride,
    /// A different subtitle is on now: stop following (the timing stays remembered).
    TrackChanged,
}

/// A multi-part [`SyncMap`] being followed while the film plays: the player's subtitle delay
/// is kept at `map.delay_at(position)` (with subtitle speed 1), so a file whose shift changes
/// mid-film — a scene one release has and the other hasn't — stays in time all the way
/// through, without rewriting the file. A single-part map needs none of this: a constant
/// speed + delay is applied once instead.
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveSyncMap {
    map: SyncMap,
    /// The mpv subtitle track id the map was activated for, when known.
    sid: Option<String>,
    /// The memory key the map is remembered by, so a manual override can forget it.
    key: Option<String>,
    applied_ms: Option<i64>,
}

impl ActiveSyncMap {
    pub fn new(map: SyncMap, sid: Option<String>, key: Option<String>, applied_ms: i64) -> Self {
        Self { map, sid, key, applied_ms: Some(applied_ms) }
    }

    pub fn map(&self) -> &SyncMap {
        &self.map
    }

    pub fn key(&self) -> Option<&str> {
        self.key.as_deref()
    }

    /// One position tick: is the delay the map wants now different enough from what is set?
    /// A delay (or speed) the viewer changed by hand — away from what we last applied — or a
    /// different subtitle track stops the following at once: the viewer's own timing comes first.
    pub fn tick(&mut self, time_pos: f64, current_delay_ms: i64, current_speed: f64, current_sid: Option<&str>) -> SyncTick {
        if let (Some(active_sid), Some(now_sid)) = (&self.sid, current_sid) {
            if active_sid != now_sid {
                return SyncTick::TrackChanged;
            }
        }
        if (current_speed - 1.0).abs() > 0.0005 {
            return SyncTick::ManualOverride;
        }
        if let Some(applied) = self.applied_ms {
            if (current_delay_ms - applied).abs() > 5 {
                return SyncTick::ManualOverride;
            }
        }
        let desired = ((self.map.delay_at(time_pos) * 1000.0).round() as i64).clamp(-60_000, 60_000);
        match self.applied_ms {
            Some(applied) if (desired - applied).abs() < 50 => SyncTick::Keep,
            _ if (desired - current_delay_ms).abs() < 50 => {
                self.applied_ms = Some(current_delay_ms);
                SyncTick::Keep
            }
            _ => {
                self.applied_ms = Some(desired);
                SyncTick::Apply(desired)
            }
        }
    }
}

/// Checking a followed map ahead as the film plays (VyseTV's `_checkAhead`): every few
/// minutes a short stretch just ahead of where the film plays is heard and checked against
/// the map ([`crate::autosync_audio::check_speech`] / [`crate::word_sync::check_words`]). A
/// stretch that agrees adds to the count of places checked; one that doesn't is heard again
/// a minute on, and when that says the same, the map takes a new part from between the two
/// (a scene one release has and the other hasn't, or a file that slowly slides). The apps
/// own the hearing (threads, timers); this only keeps the schedule and the doubt.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckAhead {
    due: std::time::Instant,
    agreed_up_to: f64,
    doubt: Option<(f64, f64)>, // (shift, stretch start)
    places: usize,
}

impl CheckAhead {
    /// First check three minutes after a fit found by listening, agreed up to film time `agreed_up_to`.
    pub fn new(places: usize, agreed_up_to: f64) -> Self {
        Self::new_at(places, agreed_up_to, std::time::Instant::now())
    }

    pub fn new_at(places: usize, agreed_up_to: f64, now: std::time::Instant) -> Self {
        Self { due: now + std::time::Duration::from_secs(180), agreed_up_to, doubt: None, places }
    }

    pub fn due(&self, now: std::time::Instant) -> bool {
        now >= self.due
    }

    pub fn places(&self) -> usize {
        self.places
    }

    /// No usable stretch was found ahead: try again in `minutes`.
    pub fn reschedule(&mut self, now: std::time::Instant, minutes: u64) {
        self.due = now + std::time::Duration::from_secs(minutes * 60);
    }

    /// The stretch heard agrees with the map at `heard_end`.
    pub fn on_agree(&mut self, heard_end: f64, now: std::time::Instant) {
        self.places += 1;
        self.agreed_up_to = heard_end;
        self.doubt = None;
        self.reschedule(now, 5);
    }

    /// The stretch said nothing clear: try again in four minutes (a doubt stands).
    pub fn on_unclear(&mut self, now: std::time::Instant) {
        self.reschedule(now, 4);
    }

    /// The stretch heard says `local_shift` where the map has its own. Once could be a stray:
    /// heard again a minute on. Twice the same: a new part from halfway between what was
    /// agreed and the doubting stretch, at the average shift.
    pub fn on_mismatch(&mut self, local_shift: f64, heard_start: f64, heard_end: f64, map: &SyncMap, now: std::time::Instant) -> Option<SyncMap> {
        let doubt_stands = self.doubt.is_some_and(|(shift, _)| (shift - local_shift).abs() <= 0.35);
        if !doubt_stands {
            self.doubt = Some((local_shift, heard_start));
            self.reschedule(now, 1);
            return None;
        }
        let (doubt_shift, doubt_at) = self.doubt.unwrap();
        let (speed, _) = map.part_at(heard_start);
        let from = (self.agreed_up_to + doubt_at) / 2.0;
        let new_map = map.from(from, speed, (local_shift + doubt_shift) / 2.0);
        self.agreed_up_to = heard_end;
        self.doubt = None;
        self.places += 2;
        self.reschedule(now, 5);
        Some(new_map)
    }
}

/// What a timing is remembered by: the media kind, the title and episode ids, the release
/// (its name without a trailing size like `(1.2 GB)`), the stream's length in whole seconds
/// (as a release is identified by its length) and the subtitle file's URL. `None` until the
/// ids, the length and the file are known — a timing without them cannot be found again.
pub fn sync_key(kind: &str, parent_id: &str, video_id: &str, release: &str, duration_secs: f64, subtitle_url: &str) -> Option<String> {
    if parent_id.is_empty() || video_id.is_empty() || subtitle_url.is_empty() || !duration_secs.is_finite() || duration_secs <= 0.0 {
        return None;
    }
    let mut release = release.trim_end();
    if release.ends_with(')') {
        if let Some(open) = release.rfind('(') {
            release = release[..open].trim_end();
        }
    }
    Some(format!("{kind}:{parent_id}:{video_id}|{release}|{}|{subtitle_url}", duration_secs as i64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_map_delay_and_film() {
        let map = SyncMap::single(25.0 / 23.976, -1.5);
        assert!(!map.simple());
        let t = 1000.0;
        // film = c * speed + shift; delayAt(t) inverts it.
        let c = (t + 1.5) / (25.0 / 23.976);
        assert!((map.delay_at(t) - (t - c)).abs() < 1e-9);
        assert!((map.film_at(c) - t).abs() < 1e-9);
        assert!(SyncMap::single(1.0, 2.0).simple());
        assert_eq!(SyncMap::single(1.0, 2.0).delay_at(500.0), 2.0);
    }

    #[test]
    fn multi_part_map_boundaries_and_truncation() {
        let map = SyncMap::from_parts(vec![
            SyncPart { from_secs: 100.0, speed: 1.0, shift_secs: 5.0 },
            SyncPart { from_secs: f64::NEG_INFINITY, speed: 1.0, shift_secs: 0.0 },
        ])
        .unwrap();
        assert_eq!(map.part_at(50.0), (1.0, 0.0));
        assert_eq!(map.part_at(150.0), (1.0, 5.0));
        assert_eq!(map.film_at(50.0), 50.0);
        assert_eq!(map.film_at(96.0), 101.0);
        let truncated = map.from(120.0, 1.0, 9.0);
        assert_eq!(truncated.parts().len(), 3);
        assert_eq!(truncated.part_at(200.0), (1.0, 9.0));
        assert!(SyncMap::from_parts(vec![]).is_none());
        assert!(SyncMap::from_parts(vec![SyncPart { from_secs: 0.0, speed: 0.0, shift_secs: 0.0 }]).is_none());
    }

    #[test]
    fn memory_recall_remember_forget_and_lru() {
        let mut memory = SyncMemory::default();
        assert!(memory.is_empty());
        assert!(memory.recall("k").is_none());
        memory.remember("k", SyncMap::single(1.0, 2.4), "the dialogue");
        let hit = memory.recall("k").unwrap();
        assert_eq!(hit.by, "the dialogue");
        assert_eq!(hit.map.as_single(), Some((1.0, 2.4)));
        // Re-remembering replaces and makes it the newest.
        memory.remember("k", SyncMap::single(1.0, -1.0), "again");
        assert_eq!(memory.len(), 1);
        assert_eq!(memory.recall("k").unwrap().map.as_single(), Some((1.0, -1.0)));
        // Past the cap the oldest go first.
        for i in 0..MAX_MEMORY {
            memory.remember(format!("key-{i}"), SyncMap::single(1.0, i as f64), "test");
        }
        assert_eq!(memory.len(), MAX_MEMORY);
        assert!(memory.recall("k").is_none());
        assert!(memory.recall(&format!("key-{}", MAX_MEMORY - 1)).is_some());
        assert!(memory.forget(&format!("key-{}", MAX_MEMORY - 1)));
        assert!(!memory.forget("never-there"));
    }

    #[test]
    fn memory_round_trips_through_json() {
        let mut memory = SyncMemory::default();
        memory.remember("a", SyncMap::single(25.0 / 23.976, -1.5), "the video's own subtitles");
        memory.remember("b", SyncMap::from_parts(vec![SyncPart { from_secs: 60.0, speed: 1.0, shift_secs: 3.0 }]).unwrap(), "the dialogue");
        let json = serde_json::to_string(&memory).unwrap();
        let loaded: SyncMemory = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded, memory);
        assert_eq!(loaded.recall("b").unwrap().by, "the dialogue");
        // A foreign/empty document reads as empty rather than failing.
        assert_eq!(serde_json::from_str::<SyncMemory>("{}").unwrap(), SyncMemory::default());
    }

    #[test]
    fn active_map_ticks_and_stops_for_the_viewer() {
        // Two parts: +2 s before 1000 s, −3 s after (film time).
        let map = SyncMap::from_parts(vec![
            SyncPart { from_secs: -1e9, speed: 1.0, shift_secs: 2.0 },
            SyncPart { from_secs: 1000.0, speed: 1.0, shift_secs: -3.0 },
        ])
        .unwrap();
        let mut active = ActiveSyncMap::new(map.clone(), Some("7".into()), Some("key".into()), 2000);
        assert_eq!(active.key(), Some("key"));
        // Same delay as applied, same part: keep.
        assert_eq!(active.tick(500.0, 2000, 1.0, Some("7")), SyncTick::Keep);
        // Across the cut the wanted delay jumps by 5 s: apply.
        assert_eq!(active.tick(1500.0, 2000, 1.0, Some("7")), SyncTick::Apply(-3000));
        assert_eq!(active.tick(1500.0, -3000, 1.0, Some("7")), SyncTick::Keep);
        // The viewer nudged the delay by hand (+250 ms button): stop following.
        assert_eq!(active.tick(1500.0, -2750, 1.0, Some("7")), SyncTick::ManualOverride);

        let mut active = ActiveSyncMap::new(map.clone(), Some("7".into()), None, 2000);
        // A different subtitle track: stop, but that is not the viewer's timing speaking.
        assert_eq!(active.tick(500.0, 2000, 1.0, Some("9")), SyncTick::TrackChanged);
        // A subtitle speed set by hand: stop.
        assert_eq!(active.tick(500.0, 2000, 1.04, Some("7")), SyncTick::ManualOverride);
    }

    #[test]
    fn check_ahead_agrees_counts_and_splits_after_two_doubts() {
        use std::time::{Duration, Instant};
        let now = Instant::now();
        let map = SyncMap::single(1.0, 2.0);
        let mut ahead = CheckAhead::new_at(3, 1000.0, now);
        assert!(!ahead.due(now));
        assert!(ahead.due(now + Duration::from_secs(180)));
        ahead.on_agree(1030.0, now);
        assert_eq!(ahead.places(), 4);
        // One mismatch is a stray: doubt, recheck in a minute, no new part yet.
        assert!(ahead.on_mismatch(5.0, 2000.0, 2030.0, &map, now).is_none());
        assert!(!ahead.due(now + Duration::from_secs(59)));
        assert!(ahead.due(now + Duration::from_secs(60)));
        // A different mismatch replaces the doubt instead of splitting.
        assert!(ahead.on_mismatch(9.0, 2100.0, 2130.0, &map, now).is_none());
        // The same mismatch again: a new part from halfway between agreed (1030) and the
        // doubting stretch (2100), at the average shift.
        let split = ahead.on_mismatch(9.1, 2200.0, 2230.0, &map, now).expect("two doubts split the map");
        assert_eq!(split.parts().len(), 2);
        assert!((split.parts()[1].from_secs - (1030.0 + 2100.0) / 2.0).abs() < 1e-9, "{split}");
        assert!((split.parts()[1].shift_secs - 9.05).abs() < 1e-9, "{split}");
        assert_eq!(ahead.places(), 6);
        ahead.on_unclear(now);
        assert!(ahead.due(now + Duration::from_secs(240)));
    }

    #[test]
    fn key_strips_release_size_and_needs_a_known_length() {
        assert_eq!(
            sync_key("tv", "tt1", "tt1:1:2", "Server (1.2 GB) ", 3661.9, "http://x/y.srt").as_deref(),
            Some("tv:tt1:tt1:1:2|Server|3661|http://x/y.srt")
        );
        assert_eq!(sync_key("movie", "tt1", "tt1", "R", 0.0, "u"), None);
        assert_eq!(sync_key("movie", "", "tt1", "R", 10.0, "u"), None);
        assert_eq!(sync_key("movie", "tt1", "tt1", "R", 10.0, ""), None);
    }
}
