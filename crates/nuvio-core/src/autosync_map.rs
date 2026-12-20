//! Automatic subtitle sync against a reference timeline: where a downloaded subtitle file's
//! lines belong in the film, judged by when lines start in the reference (usually the
//! video's own embedded subtitles, read whole from the file's index by
//! [`crate::embedded_subs`], or heard line by line as the film plays — see
//! [`AutoSyncCollector`]).
//!
//! A Rust port of VyseTV's `auto_sync.dart` (`fitSubtitles`, `_Fitter`, `AutoSync`). Only the
//! timing is compared (when lines start), so the two files may be in different languages.
//!
//! How: a line of the reference and a line of the file "start together" when they begin
//! within 0.3 s of each other once the file is moved. For each candidate speed (frame-rate
//! mix-ups: 25 against 23.976, then over a long stretch 24/23.976 and 25/24), the shifts
//! where many starts line up are found from the differences between nearby starts, and the
//! one where the most lines start together wins. Releases differ by more than one shift (a
//! scene cut, a reel change), so the film is looked at a stretch at a time (40 lines), each
//! stretch's own shift is found, and stretches that agree make a part of the resulting
//! [`SyncMap`]. It is only used when it is clear: the speech lines up there, far more lines
//! start together there than at any other shift, and each part agrees with itself.

use crate::autosync::SyncCue;
use crate::embedded_subs::EmbeddedTrack;
use crate::sync_memory::{SyncMap, SyncPart};
use std::collections::BTreeMap;

/// A stretch of a film: start and end, in seconds.
pub type Span = (f64, f64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoSyncKind {
    /// Not enough heard yet.
    Wait,
    /// The file fits: the verdict's map says where its lines belong.
    Fits,
    /// Heard plenty (or all of it) and nothing is clear: nothing should change.
    Unclear,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AutoSyncVerdict {
    pub kind: AutoSyncKind,
    pub map: Option<SyncMap>,
    /// What was measured, for the log.
    pub why: String,
}

impl AutoSyncVerdict {
    fn new(kind: AutoSyncKind, why: impl Into<String>) -> Self {
        Self { kind, map: None, why: why.into() }
    }
}

/// Lines heard before a verdict is tried, and seconds of the film they came from.
pub const MIN_LINES: usize = 25;
pub const MIN_KNOWN: f64 = 120.0;
/// How far off a file may be, either way, in seconds.
pub const REACH: f64 = 180.0;

const TOGETHER: f64 = 0.3;
/// Frame-rate mix-ups a release may have: 25 fps against 23.976, then (seen only over a long
/// stretch) 24 against 23.976 and 25 against 24.
const SPEEDS: [f64; 6] = [25.0 / 23.976, 23.976 / 25.0, 24.0 / 23.976, 23.976 / 24.0, 25.0 / 24.0, 24.0 / 25.0];
/// Over how much of the film the slow frame-rate mix-ups are looked for too.
const LONG: f64 = 1200.0;

/// The spans of `cues`, in seconds (its own, unmoved).
pub fn spans_of(cues: &[SyncCue]) -> Vec<Span> {
    cues.iter().filter(|c| c.end_ms > c.start_ms).map(|c| (c.start_ms as f64 / 1000.0, c.end_ms as f64 / 1000.0)).collect()
}

/// The best embedded reference track to time a file against: a full track (not a handful of
/// forced lines), in the file's language first, then English, then the one with most lines.
pub fn pick_reference_track<'a>(tracks: &'a [EmbeddedTrack], want_lang: Option<&str>) -> Option<&'a EmbeddedTrack> {
    fn primary2(lang: &str) -> String {
        lang.chars().filter(|c| c.is_ascii_alphabetic()).take(2).collect::<String>().to_ascii_lowercase()
    }
    let want = want_lang.map(primary2);
    let rank = |track: &EmbeddedTrack| -> (u8, usize) {
        let lang = track.language.as_deref().map(primary2).unwrap_or_default();
        let by_lang = if want.as_deref() == Some(lang.as_str()) && !lang.is_empty() {
            0
        } else if lang == "en" {
            1
        } else {
            2
        };
        (by_lang, usize::MAX - track.cues.len())
    };
    tracks.iter().filter(|t| t.cues.len() >= MIN_LINES).min_by_key(|t| rank(t))
}

/// Where `file`'s lines belong, judged by the video's own lines `video` (film seconds),
/// which are all known within `known` (the stretches played, or the whole film). `whole`:
/// the reference is complete (the file's index), so there is nothing to wait for.
pub fn fit_subtitles(video: &[Span], file: &[Span], known: &[Span], whole: bool) -> AutoSyncVerdict {
    let no = if whole { AutoSyncKind::Unclear } else { AutoSyncKind::Wait };
    let w = union_spans(known);
    let f = Fitter::new(video, file, &w);
    let n = f.rs.len();
    let heard = format!("{n} lines over {}s", spans_length(&w).round());
    if n < MIN_LINES || spans_length(&w) < MIN_KNOWN || f.fs.is_empty() {
        return AutoSyncVerdict::new(no, format!("{heard}: too few"));
    }

    // The speed: the one where the most lines start together.
    let long = spans_length(&w) > LONG;
    let mid = f.rs[n / 2];
    let mut top = f.best(1.0, 0, n, -REACH, REACH);
    let speeds: &[f64] = if long { &SPEEDS } else { &SPEEDS[..2] };
    for &s in speeds {
        let c = mid * (1.0 - s);
        let b = f.best(s, 0, n, c - REACH, c + REACH);
        if b.count as f64 >= top.count as f64 * 1.15 + 3.0 {
            top = b;
        }
    }
    let speed = top.speed;

    // The stretches, each fitted on its own.
    let size = if n >= 160 { 40 } else { ((n as f64 / 4.0).ceil() as usize).max(12) };
    let mut stretches: Vec<(usize, usize)> = Vec::new();
    let mut a = 0;
    while a < n {
        let b = (a + size).min(n);
        if b - a < 8 && !stretches.is_empty() {
            stretches.last_mut().unwrap().1 = b;
        } else {
            stretches.push((a, b));
        }
        a += size;
    }
    let looks: Vec<Fit> = stretches.iter().map(|&(a, b)| f.best(speed, a, b, top.shift - REACH, top.shift + REACH)).collect();
    let clear: Vec<bool> = stretches
        .iter()
        .enumerate()
        .map(|(k, &(a, b))| looks[k].clear(b - a, f.files_in(speed, looks[k].shift, f.rs[a], f.rs[b - 1] + 1.0)))
        .collect();
    let mut why = format!(
        "{heard}: {}{} of {} stretches clear",
        if speed == 1.0 { String::new() } else { format!("speed {speed:.4}, ") },
        clear.iter().filter(|c| **c).count(),
        stretches.len()
    );

    // Parts: clear stretches within 0.3 s of the first of them run together; a stretch that
    // isn't clear goes along with the part it is in.
    let mut parts: Vec<(usize, usize, f64, usize)> = Vec::new(); // lines [a, b), shift, clear stretches in it
    for (k, &(a, b)) in stretches.iter().enumerate() {
        if clear[k] && (parts.is_empty() || (looks[k].shift - parts.last().unwrap().2).abs() > 0.3) {
            parts.push((if parts.is_empty() { 0 } else { a }, b, looks[k].shift, 1));
        } else if let Some(last) = parts.last_mut() {
            last.1 = b;
            last.3 += usize::from(clear[k]);
        }
    }
    if parts.is_empty() {
        return AutoSyncVerdict::new(no, why);
    }
    // A lone stretch far off from the parts on both sides, which agree: a fluke.
    let mut k = 1;
    while k + 1 < parts.len() {
        let shift = parts[k].2;
        if parts[k].3 == 1 && (parts[k - 1].2 - parts[k + 1].2).abs() <= 0.3 && (shift - parts[k - 1].2).abs() > 1.0 {
            let merged = (parts[k - 1].0, parts[k + 1].1, parts[k - 1].2, parts[k - 1].3 + parts[k + 1].3);
            parts[k - 1] = merged;
            parts.drain(k..=k + 1);
            // (Re-examine this index: the following part now sits here, as the original's k-- does.)
            continue;
        }
        k += 1;
    }
    let shifts: Vec<f64> = parts.iter().map(|&(a, b, shift, _)| f.centre(speed, shift, a, b)).collect();

    // Each stretch must agree with its part (the whole of a short one: like each half
    // agreeing). In a long one, a stretch the file has next to no lines for has nothing to say.
    let (mut agree, mut said) = (0usize, 0usize);
    for &(a, b) in &stretches {
        let p = parts.partition_point(|part| part.0 <= a);
        let shift = shifts[p.saturating_sub(1)];
        if long && (f.files_in(speed, shift, f.rs[a], f.rs[b - 1] + 1.0) as f64) < (b - a) as f64 * 0.3 {
            continue;
        }
        said += 1;
        let here = f.best(speed, a, b, shift - 3.0, shift + 3.0);
        if (here.shift - shift).abs() <= 0.3 && (f.count(speed, shift, a, b) as f64) >= (b - a) as f64 * 0.3 {
            agree += 1;
        }
    }
    why = format!("{why}, {agree} of {said} agree with their part");
    if said < (if long { 3 } else { stretches.len() }) || (agree as f64) < said as f64 * (if long { 0.6 } else { 1.0 }) {
        return AutoSyncVerdict::new(no, why);
    }

    // Where one part ends and the next begins: between the last line that fits the one and
    // the first that fits the other.
    let mut map_parts = vec![SyncPart { from_secs: -1e9, speed, shift_secs: shifts[0] }];
    for k in 1..parts.len() {
        let (lo, hi) = (parts[k - 1].0, parts[k].1);
        let (mut split, mut best) = (parts[k].0, -1i64);
        for i in (lo + 1)..hi {
            let score = f.count(speed, shifts[k - 1], lo, i) as i64 + f.count(speed, shifts[k], i, hi) as i64;
            if score > best {
                (split, best) = (i, score);
            }
        }
        map_parts.push(SyncPart { from_secs: (f.rs[split - 1] + f.rs[split]) / 2.0, speed, shift_secs: shifts[k] });
    }
    let Some(result) = SyncMap::from_parts(map_parts) else {
        return AutoSyncVerdict::new(no, why);
    };
    let mut together = 0usize;
    for i in 0..n {
        let (s, d) = result.part_at(f.rs[i]);
        if f.count(s, d, i, i + 1) > 0 {
            together += 1;
        }
    }
    let speech = f.overlap(&result);
    why = format!("{why} -> {result}, {}% of lines start together, speech {speech:.2}", (together as f64 / n as f64 * 100.0).round());
    if (together as f64) < n as f64 * 0.35 || speech < (if long { 0.35 } else { 0.45 }) {
        return AutoSyncVerdict::new(no, why);
    }
    AutoSyncVerdict { kind: AutoSyncKind::Fits, map: Some(result), why }
}

/// The best shift at one speed: `count` lines start together there, `elsewhere` at the best
/// other shift more than 1.5 s away.
#[derive(Debug, Clone, Copy)]
struct Fit {
    speed: f64,
    shift: f64,
    count: usize,
    elsewhere: usize,
}

impl Fit {
    /// Most of the lines start together, and nowhere else comes close. `videos`: lines of the
    /// video looked at; `files`: the file's lines that land among them.
    fn clear(&self, videos: usize, files: usize) -> bool {
        self.count >= 8 && (self.count as f64) >= (videos.max(files) as f64) * 0.4 && (self.elsewhere as f64) <= (self.count as f64) * 0.6
    }
}

struct Fitter {
    rs: Vec<f64>,
    speech: Vec<Span>,
    fs: Vec<f64>,
    file_speech: Vec<Span>,
    known: Vec<Span>,
}

impl Fitter {
    fn new(video: &[Span], file: &[Span], known: &[Span]) -> Self {
        let mut v: Vec<Span> = video.iter().copied().filter(|l| l.1 > l.0 && inside(known, l.0)).collect();
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        let speech = clip_spans(&union_spans(&v), known);
        let mut f: Vec<Span> = file.iter().copied().filter(|l| l.1 > l.0).collect();
        f.sort_by(|a, b| a.0.total_cmp(&b.0));
        Self {
            rs: v.iter().map(|l| l.0).collect(),
            speech,
            fs: f.iter().map(|l| l.0).collect(),
            file_speech: union_spans(&f),
            known: known.to_vec(),
        }
    }

    /// The file's line nearest to starting with the video's line `i`, moved by `d` after `s`:
    /// its index (-1 when none), and how far off it is (video minus file).
    fn nearest(&self, s: f64, d: f64, i: usize) -> (isize, f64) {
        let r = self.rs[i];
        let j = below(&self.fs, (r - d) / s);
        let (mut k, mut off) = (-1isize, f64::INFINITY);
        for c in [j.wrapping_sub(1), j] {
            if j == 0 && c == usize::MAX {
                continue;
            }
            if c < self.fs.len() {
                let e = r - (self.fs[c] * s + d);
                if e.abs() < off.abs() {
                    (k, off) = (c as isize, e);
                }
            }
        }
        (k, off)
    }

    /// How many of the video's lines `[a, b)` start together with one of the file's, moved by
    /// `d` after `s`.
    fn count(&self, s: f64, d: f64, a: usize, b: usize) -> usize {
        let mut n = 0;
        for i in a..b {
            let r = self.rs[i];
            let j = below(&self.fs, (r - TOGETHER - d) / s);
            if j < self.fs.len() && self.fs[j] * s + d <= r + TOGETHER {
                n += 1;
            }
        }
        n
    }

    /// The file's lines that start, moved, among what is known (between `t0` and `t1`).
    fn files_in(&self, s: f64, d: f64, t0: f64, t1: f64) -> usize {
        let mut n = 0usize;
        for w in &self.known {
            let a = w.0.max(t0);
            let b = w.1.min(t1);
            if b > a {
                n += below(&self.fs, (b - d) / s) - below(&self.fs, (a - d) / s);
            }
        }
        n
    }

    /// The best shift for lines `[a, b)` at speed `s`, between `lo` and `hi`.
    fn best(&self, s: f64, a: usize, b: usize, lo: f64, hi: f64) -> Fit {
        // How far apart nearby starts are, in 0.1 s steps, smoothed over 0.3 s.
        const BIN: f64 = 0.1;
        let size = ((hi - lo) / BIN).ceil() as usize + 1;
        let mut h = vec![0.0f64; size];
        for i in a..b {
            let r = self.rs[i];
            for j in below(&self.fs, (r - hi) / s)..self.fs.len() {
                let d = r - self.fs[j] * s;
                if d < lo {
                    break;
                }
                let idx = ((d - lo) / BIN).round() as usize;
                if idx < size {
                    h[idx] += 1.0;
                }
            }
        }
        let mut sm = vec![0.0f64; size];
        for k in 0..size {
            let mut t = 0.0;
            for q in -3i32..=3 {
                let x = k as i32 + q;
                if x >= 0 && (x as usize) < size {
                    t += h[x as usize] * (4.0 - q.abs() as f64);
                }
            }
            sm[k] = t;
        }
        // The twelve highest places, a second apart at least, each looked at closely.
        let mut order: Vec<usize> = (0..size).filter(|&k| sm[k] > 0.0).collect();
        order.sort_by(|&x, &y| sm[y].total_cmp(&sm[x]));
        let mut picked: Vec<usize> = Vec::new();
        for k in order {
            if picked.iter().all(|&p| (p as isize - k as isize).abs() >= 10) {
                picked.push(k);
            }
            if picked.len() == 12 {
                break;
            }
        }
        let mut top = Fit { speed: s, shift: 0.0, count: 0, elsewhere: 0 };
        let mut found: Vec<(f64, usize)> = Vec::new();
        for &k in &picked {
            // (Lines that start within 0.3 s count the same over a stretch of shifts: its middle.)
            let counts: Vec<usize> = (-3i32..=3).map(|q| self.count(s, lo + (k as f64 + q as f64) * BIN, a, b)).collect();
            let m0 = *counts.iter().max().unwrap_or(&0);
            let at: Vec<i32> = counts.iter().enumerate().filter(|&(_, &c)| c == m0).map(|(q, _)| q as i32).collect();
            let mut d = lo + (k as f64 - 3.0 + at[at.len() / 2] as f64) * BIN;
            d = self.centre(s, d, a, b);
            let m = self.count(s, d, a, b);
            found.push((d, m));
            if m > top.count {
                top = Fit { speed: s, shift: d, count: m, elsewhere: 0 };
            }
        }
        let mut elsewhere = 0usize;
        for (d, m) in found {
            if (d - top.shift).abs() > 1.5 && m > elsewhere {
                elsewhere = m;
            }
        }
        Fit { elsewhere, ..top }
    }

    /// `d` moved to the middle of how far off the lines that start together are.
    fn centre(&self, s: f64, d: f64, a: usize, b: usize) -> f64 {
        let mut off: Vec<f64> = (a..b)
            .map(|i| self.nearest(s, d, i).1)
            .filter(|e| e.abs() <= TOGETHER + 0.05)
            .collect();
        if off.is_empty() {
            return d;
        }
        off.sort_by(|x, y| x.total_cmp(y));
        d + off[off.len() / 2]
    }

    /// Speech that lines up, over all the speech, inside what is known: the video's against
    /// the file's, placed by `m` part by part.
    fn overlap(&self, m: &SyncMap) -> f64 {
        let (mut inter, mut union) = (0.0, 0.0);
        for (k, part) in m.parts().iter().enumerate() {
            let lo = if k == 0 { -1e9 } else { part.from_secs };
            let hi = if k + 1 < m.parts().len() { m.parts()[k + 1].from_secs } else { 1e9 };
            let window = clip_spans(&self.known, &[(lo, hi)]);
            let moved_src: Vec<Span> = self.file_speech.iter().map(|l| (l.0 * part.speed + part.shift_secs, l.1 * part.speed + part.shift_secs)).collect();
            let moved = clip_spans(&union_spans(&moved_src), &window);
            let mine = clip_spans(&self.speech, &window);
            let both = spans_length(&clip_spans(&mine, &moved));
            inter += both;
            union += spans_length(&mine) + spans_length(&moved) - both;
        }
        if union <= 0.0 { 0.0 } else { inter / union }
    }
}

/// How many of `a` are below `x`.
fn below(a: &[f64], x: f64) -> usize {
    a.partition_point(|v| *v < x)
}

fn inside(w: &[Span], t: f64) -> bool {
    w.iter().any(|s| t >= s.0 && t < s.1)
}

fn spans_length(spans: &[Span]) -> f64 {
    spans.iter().map(|s| s.1 - s.0).sum()
}

/// `spans` sorted, with the ones that overlap joined.
fn union_spans(spans: &[Span]) -> Vec<Span> {
    let mut sorted: Vec<Span> = spans.iter().copied().filter(|s| s.1 > s.0).collect();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<Span> = Vec::new();
    for s in sorted {
        if let Some(last) = out.last_mut() {
            if s.0 <= last.1 {
                if s.1 > last.1 {
                    last.1 = s.1;
                }
                continue;
            }
        }
        out.push(s);
    }
    out
}

/// The parts of `a` inside `b` (both sorted, none overlapping).
fn clip_spans(a: &[Span], b: &[Span]) -> Vec<Span> {
    let mut out = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < a.len() && j < b.len() {
        let s = a[i].0.max(b[j].0);
        let e = a[i].1.min(b[j].1);
        if e > s {
            out.push((s, e));
        }
        if a[i].1 < b[j].1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

/// Collects the video's own lines as the film plays (mpv's hidden second track) and the
/// stretches of the film played, for [`fit_subtitles`]. Prepared for the live-following mode;
/// the whole-film index path does not need it.
pub struct AutoSyncCollector {
    file: Vec<Span>,
    heard: BTreeMap<i64, Span>,
    played_spans: Vec<Span>,
    now: Option<Span>,
}

impl AutoSyncCollector {
    /// With this many lines heard and nothing clear, it gives up.
    pub const MAX_LINES: usize = 220;

    /// `file`: the downloaded file's lines, in its own seconds.
    pub fn new(file: impl IntoIterator<Item = Span>) -> Self {
        Self { file: file.into_iter().filter(|s| s.1 > s.0).collect(), heard: BTreeMap::new(), played_spans: Vec::new(), now: None }
    }

    /// Lines of the video's own track heard so far.
    pub fn line_count(&self) -> usize {
        self.heard.len()
    }

    /// The stretches of the film played.
    pub fn played(&self) -> Vec<Span> {
        let mut all = self.played_spans.clone();
        if let Some(now) = self.now {
            if now.1 > now.0 {
                all.push(now);
            }
        }
        union_spans(&all)
    }

    /// The video's lines heard, in film seconds.
    pub fn heard(&self) -> Vec<Span> {
        self.heard.values().copied().collect()
    }

    /// The file's lines, in its own seconds.
    pub fn file_spans(&self) -> Vec<Span> {
        self.file.clone()
    }

    /// A line of the video's own track, in seconds of the film.
    pub fn line(&mut self, start: f64, end: f64) {
        if end > start {
            self.heard.insert((start * 1000.0).round() as i64, (start, end));
        }
    }

    /// Where the film is now: a steady clock grows the stretch being played, a jump (a seek)
    /// starts another.
    pub fn position(&mut self, at: f64) {
        if let Some(now) = self.now {
            if at >= now.0 && at <= now.1 + 3.0 {
                if at > now.1 {
                    self.now = Some((now.0, at));
                }
                return;
            }
            if now.1 > now.0 {
                self.played_spans.push(now);
            }
        }
        self.now = Some((at, at));
    }

    /// Where the file fits, from what was heard so far. After [`AutoSyncCollector::MAX_LINES`]
    /// lines with nothing clear, it says so.
    pub fn verdict(&self) -> AutoSyncVerdict {
        let v = fit_subtitles(&self.heard(), &self.file, &self.played(), false);
        if v.kind == AutoSyncKind::Wait && self.heard.len() >= Self::MAX_LINES {
            return AutoSyncVerdict::new(AutoSyncKind::Unclear, v.why);
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up film's own lines: 1–3.5 s lines with irregular pauses (xorshift, like
    /// VyseTV's `filmLines` test helper).
    fn film_lines(seed: u64, until: f64) -> Vec<Span> {
        let mut state = seed | 1;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        let pauses = [0.1, 0.2, 0.4, 0.8, 1.5, 3.0, 6.0];
        let mut out = Vec::new();
        let mut t = 4.0;
        while t < until {
            let d = 1.0 + next() * 2.5;
            out.push((t, t + d));
            t += d + pauses[(next() * 7.0) as usize % 7];
        }
        out
    }

    /// The same speech timed for another release: `shift` seconds (the file's line is at
    /// `film/scale − shift, so the fit must move it by +shift at `scale`), each time jittered
    /// a little. `shift_at(film_time)` allows the shift to change mid-film (a scene cut).
    fn retimed(film: &[Span], shift_at: impl Fn(f64) -> f64, seed: u64, scale: f64) -> Vec<Span> {
        let mut state = seed | 1;
        let mut jaw = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            ((state >> 11) as f64 / (1u64 << 53) as f64 - 0.5) * 0.3
        };
        film.iter()
            .map(|&(a, b)| (a / scale - shift_at(a) + jaw(), b / scale - shift_at(a) + jaw()))
            .filter(|s| s.1 > s.0)
            .collect()
    }

    fn fit_whole(video: &[Span], file: &[Span]) -> AutoSyncVerdict {
        let end = video.last().map(|l| l.1).unwrap_or(0.0) + 1.0;
        fit_subtitles(video, file, &[(0.0, end)], true)
    }

    #[test]
    fn finds_a_plain_shift() {
        let film = film_lines(11, 600.0);
        let file = retimed(&film, |_| 2.4, 23, 1.0);
        let v = fit_whole(&film, &file);
        assert_eq!(v.kind, AutoSyncKind::Fits, "{}", v.why);
        let why = v.why.clone();
        let map = v.map.unwrap();
        let (speed, shift) = map.as_single().expect("one part");
        assert_eq!(speed, 1.0, "{why}");
        assert!((shift - 2.4).abs() < 0.2, "shift {shift}, {why}");
    }

    #[test]
    fn finds_a_frame_rate_speed_and_shift() {
        let film = film_lines(7, 2400.0);
        let scale = 25.0 / 23.976;
        let file = retimed(&film, |_| -1.8, 29, scale);
        let v = fit_whole(&film, &file);
        assert_eq!(v.kind, AutoSyncKind::Fits, "{}", v.why);
        let why = v.why.clone();
        let map = v.map.unwrap();
        let (speed, shift) = map.as_single().expect("one part");
        assert!((speed - scale).abs() < 0.002, "speed {speed} vs {scale}, {why}");
        assert!((shift + 1.8).abs() < 0.3, "shift {shift}, {why}");
    }

    #[test]
    fn finds_a_scene_cut_as_two_parts() {
        let film = film_lines(13, 2400.0);
        // Shift +2 s before the cut at 1200 s, −3 s after it (a scene only one release has).
        let file = retimed(&film, |t| if t < 1200.0 { 2.0 } else { -3.0 }, 37, 1.0);
        let v = fit_whole(&film, &file);
        assert_eq!(v.kind, AutoSyncKind::Fits, "{}", v.why);
        let map = v.map.unwrap();
        assert!(map.parts().len() >= 2, "expected >= 2 parts, got {map} ({})", v.why);
        assert!((map.part_at(600.0).1 - 2.0).abs() < 0.35, "early shift {}, map {map}", map.part_at(600.0).1);
        assert!((map.part_at(1800.0).1 + 3.0).abs() < 0.35, "late shift {}, map {map}", map.part_at(1800.0).1);
        // The file's line at film 600 sits 2 s late in the file; delayAt undoes it.
        assert!((map.delay_at(600.0) - 2.0).abs() < 0.35);
        assert!((map.delay_at(1800.0) + 3.0).abs() < 0.35);
    }

    #[test]
    fn rejects_an_unrelated_file_and_too_little() {
        let film = film_lines(3, 2400.0);
        let other = film_lines(99, 2400.0);
        let v = fit_whole(&film, &other);
        assert_ne!(v.kind, AutoSyncKind::Fits, "{}", v.why);
        let few = fit_whole(&film[..10], &film[..10]);
        assert_ne!(few.kind, AutoSyncKind::Fits);
        assert_eq!(few.kind, AutoSyncKind::Unclear); // whole: nothing to wait for
    }

    #[test]
    fn collector_gathers_heard_lines_and_played_spans() {
        let film = film_lines(5, 600.0);
        let file = retimed(&film, |_| 1.5, 41, 1.0);
        let mut collector = AutoSyncCollector::new(file);
        for t in (0..=600).step_by(1).map(|s| s as f64 * 0.5) {
            collector.position(t);
            for &l in &film {
                if (l.0 > t - 0.5 && l.0 <= t) || (t == 0.0 && l.0 <= t && t < l.1) {
                    collector.line(l.0, l.1);
                }
            }
        }
        assert!(collector.line_count() >= MIN_LINES);
        let v = collector.verdict();
        assert_eq!(v.kind, AutoSyncKind::Fits, "{}", v.why);
        assert!((v.map.unwrap().part_at(300.0).1 - 1.5).abs() < 0.3);
    }

    #[test]
    fn picks_the_same_language_reference_first() {
        let cues = |n: usize| (0..n).map(|i| SyncCue { start_ms: i as i64 * 4000, end_ms: i as i64 * 4000 + 1000, text: "x".into() }).collect();
        let tracks = vec![
            EmbeddedTrack { id: "mkv:2".into(), language: Some("eng".into()), kind: "sub".into(), cues: cues(400) },
            EmbeddedTrack { id: "mkv:3".into(), language: Some("ara".into()), kind: "sub".into(), cues: cues(100) },
            EmbeddedTrack { id: "mkv:4".into(), language: Some("ara".into()), kind: "sub".into(), cues: cues(3) },
        ];
        assert_eq!(pick_reference_track(&tracks, Some("ar")).unwrap().id, "mkv:3");
        assert_eq!(pick_reference_track(&tracks, Some("fr")).unwrap().id, "mkv:2"); // English next
        assert_eq!(pick_reference_track(&tracks, None).unwrap().id, "mkv:2"); // then most lines
        assert!(pick_reference_track(&tracks[2..], Some("ar")).is_none()); // too few lines
    }
}
