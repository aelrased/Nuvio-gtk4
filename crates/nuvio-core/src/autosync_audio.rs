//! Automatic subtitle sync by ear: align a downloaded subtitle file with when people speak in a
//! video that has no subtitles of its own. Contributed by aelrased (pull request #6), after the
//! approach of VyseTV's `sound_sync.dart`.
//!
//! A `Heard` spot is 10 ms speech flags (1/0) decoded from a short stretch of the film's sound
//! (`voice_activity::detect_speech`). The file's lines are turned into a line-or-not signal at the
//! same rate; Pearson correlation over every shift finds where the two agree far better than
//! anywhere else. Several stretches must agree on their own before a match is trusted.

use crate::autosync::SyncCue;
use crate::sync_memory::SyncMap;

/// A stretch of a film's sound: film seconds where it starts, and 100 speech flags per second.
#[derive(Debug, Clone)]
pub struct Heard {
    pub start: f64,
    pub speech: Vec<u8>,
}

impl Heard {
    pub fn end(&self) -> f64 {
        self.start + self.speech.len() as f64 / 100.0
    }
}

/// A confident affine match: subtitle time × `scale` + `shift` = film time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AudioMatch {
    pub scale: f64,
    /// Seconds.
    pub shift: f64,
    /// Pearson correlation at the best shift.
    pub score: f64,
    /// Best correlation more than 2.5 s away.
    pub elsewhere: f64,
    /// Stretches whose own best shift agrees.
    pub agree: usize,
}

const SCALES: [f64; 7] = [1.0, 24.0 / 23.976, 23.976 / 24.0, 25.0 / 23.976, 23.976 / 25.0, 25.0 / 24.0, 24.0 / 25.0];
const REACH: usize = 120; // seconds
const TENTHS: usize = 10;

/// Filters a subtitle file down to lines that are someone speaking: not a sound description or a
/// song, which the audio has no speech for.
pub fn spoken_lines(cues: &[SyncCue]) -> Vec<(f64, f64)> {
    cues.iter()
        .filter(|cue| {
            let text = cue.text.to_lowercase();
            let stripped = text
                .chars()
                .filter(|c| *c != '<' && *c != '>' && *c != '{' && *c != '}')
                .collect::<String>();
            let t = stripped.trim();
            if t.is_empty() || t.chars().all(|c| "♪♫♬♩🎵🎶#*- ".contains(c)) {
                return false;
            }
            if t.starts_with('♪') || t.ends_with('♪') {
                return false;
            }
            let first = t.chars().next().unwrap();
            let last = t.chars().last().unwrap();
            if matches!(first, '[' | '(' | '（' | '【' | '「') && matches!(last, ']' | ')' | '）' | '】' | '」') {
                return false;
            }
            cue.end_ms > cue.start_ms
        })
        .map(|cue| (cue.start_ms as f64 / 1000.0, cue.end_ms as f64 / 1000.0))
        .collect()
}

/// Where to listen: `count` stretches of `length` seconds where the file has the most dialogue,
/// spread over the film, the first soon after `now` so subtitles are in time early.
pub fn listen_at(lines: &[(f64, f64)], duration: f64, now: f64, count: usize, len: f64) -> Vec<f64> {
    if duration < len * 2.0 {
        return Vec::new();
    }
    let first = (now + 15.0).max(180.0_f64.min(duration * 0.06));
    let last = duration - 360.0_f64.min(duration * 0.08) - len;
    if last <= first {
        return vec![0.0f64.max((now + 15.0).min(duration - len))];
    }
    let dialogue = |at: f64| -> f64 {
        lines
            .iter()
            .map(|(a, b)| {
                let x = a.max(at);
                let y = b.min(at + len);
                (y - x).max(0.0)
            })
            .sum()
    };
    let best_in = |from: f64, to: f64| -> f64 {
        let mut best = from;
        let mut top = -1.0;
        let mut at = from;
        while at <= to {
            let d = dialogue(at);
            if d > top {
                best = at;
                top = d;
            }
            at += 5.0;
        }
        best
    };
    let mut picked = vec![best_in(first, last.min(first + 600.0))];
    let sections = count - 1;
    let mut candidates = Vec::new();
    for k in 0..sections {
        candidates.push(best_in(
            first + (last - first) * k as f64 / sections as f64,
            first + (last - first) * (k + 1) as f64 / sections as f64,
        ));
    }
    while picked.len() < count && !candidates.is_empty() {
        candidates.sort_by(|a, b| {
            let da = picked.iter().map(|p| (a - p).abs()).fold(f64::INFINITY, f64::min);
            let db = picked.iter().map(|p| (b - p).abs()).fold(f64::INFINITY, f64::min);
            db.total_cmp(&da)
        });
        let c = candidates.remove(0);
        if picked.iter().all(|p| (c - p).abs() >= len) {
            picked.push(c);
        }
    }
    picked
}

#[derive(Clone, Copy)]
struct Peak {
    scale: f64,
    shift: f64,
    r: f64,
    elsewhere: f64,
    agree: usize,
}

/// The file's line-or-not signal at `rate` steps per second from film time `from`, file lines at
/// their times × `scale`.
fn covered(file: &[(f64, f64)], scale: f64, from: f64, count: usize, rate: usize) -> Vec<u8> {
    let mut out = vec![0u8; count];
    for (a, b) in file {
        let i0 = ((a * scale - from) * rate as f64).ceil() as isize;
        let i1 = ((b * scale - from) * rate as f64).ceil() as isize;
        if i1 <= 0 || i0 >= count as isize {
            continue;
        }
        let lo = i0.max(0) as usize;
        let hi = (i1 as usize).min(count);
        for x in out.iter_mut().take(hi).skip(lo) {
            *x = 1;
        }
    }
    out
}

fn tenths(speech: &[u8]) -> Vec<f64> {
    speech.chunks(TENTHS).map(|c| c.iter().map(|x| *x as f64).sum::<f64>() / c.len() as f64).collect()
}

fn pearson(v: &[f64], lines: &[u8]) -> f64 {
    let n = v.len().min(lines.len());
    if n == 0 {
        return 0.0;
    }
    let mut sv = 0.0;
    let mut svv = 0.0;
    let mut ss = 0.0;
    let mut svs = 0.0;
    for i in 0..n {
        sv += v[i];
        svv += v[i] * v[i];
        let l = lines[i] as f64;
        ss += l;
        svs += v[i] * l;
    }
    let var_v = svv - sv * sv / n as f64;
    let var_s = ss - ss * ss / n as f64;
    if var_v <= 0.0 || var_s <= 0.0 {
        return 0.0;
    }
    (svs - sv * ss / n as f64) / (var_v * var_s).sqrt()
}

fn search(heard: &[Heard], coarse: &[Vec<f64>], file: &[(f64, f64)], scale: f64) -> Option<Peak> {
    if heard.is_empty() {
        return None;
    }
    let reach = REACH * TENTHS;
    let mut r = vec![0.0f64; 2 * reach + 1];
    let mut own = Vec::new();
    for (k, spot) in heard.iter().enumerate() {
        let v = &coarse[k];
        let n = v.len();
        if n == 0 {
            return None;
        }
        let b0 = (spot.start * TENTHS as f64).round() as isize;
        let from = (b0 - reach as isize) as f64 / TENTHS as f64;
        let lines = covered(file, scale, from, n + 2 * reach, TENTHS);
        let mut mine = vec![0.0f64; 2 * reach + 1];
        for lag in -(reach as isize)..=reach as isize {
            let start = (reach as isize - lag) as usize;
            let slice = &lines[start..start + n];
            let flags: Vec<u8> = slice.iter().map(|x| if *x > 0 { 1 } else { 0 }).collect();
            mine[(lag + reach as isize) as usize] = pearson(v, &flags);
            r[(lag + reach as isize) as usize] += mine[(lag + reach as isize) as usize] / heard.len() as f64;
        }
        own.push(mine);
    }
    let mut top = 0usize;
    for i in 1..r.len() {
        if r[i] > r[top] {
            top = i;
        }
    }
    let mut elsewhere = -1.0f64;
    for (i, x) in r.iter().enumerate() {
        if (i as isize - top as isize).abs() > 25 && *x > elsewhere {
            elsewhere = *x;
        }
    }
    let mut agree = 0usize;
    for mine in &own {
        let mut at = top.saturating_sub(30);
        for i in top.saturating_sub(30)..=(top + 30).min(mine.len() - 1) {
            if mine[i] > mine[at] {
                at = i;
            }
        }
        if (at as isize - top as isize).abs() <= 5 {
            agree += 1;
        }
    }
    Some(Peak {
        scale,
        shift: (top as isize - reach as isize) as f64 / TENTHS as f64,
        r: r[top],
        elsewhere,
        agree,
    })
}

fn fine(heard: &[Heard], file: &[(f64, f64)], scale: f64, around: f64) -> f64 {
    let mut best = around;
    let mut top = -2.0f64;
    for k in -30..=30 {
        let shift = around + k as f64 / 100.0;
        let mut r = 0.0;
        for spot in heard {
            let n = spot.speech.len();
            let lines = covered(file, scale, spot.start - shift, n, 100);
            let flags: Vec<u8> = lines.iter().map(|x| if *x > 0 { 1 } else { 0 }).collect();
            r += pearson(
                &spot.speech.iter().map(|x| *x as f64).collect::<Vec<_>>(),
                &flags,
            );
        }
        if r > top {
            top = r;
            best = shift;
        }
    }
    best
}

/// Where the file's lines belong, judged by the speech heard in `spots`. `None` when nothing is
/// clear (waiting for more sound or the film has no usable speech).
pub fn fit_to_speech(spots: &[Heard], file: &[(f64, f64)]) -> Option<AudioMatch> {
    let heard: Vec<&Heard> = spots
        .iter()
        .filter(|s| {
            s.speech.len() >= 1000 && s.speech.iter().map(|x| *x as usize).sum::<usize>() as f64 / s.speech.len() as f64 >= 0.1
        })
        .collect();
    if heard.len() < 2 || file.is_empty() {
        return None;
    }
    let coarse: Vec<Vec<f64>> = heard.iter().map(|s| tenths(&s.speech)).collect();
    let owned: Vec<Heard> = heard.into_iter().cloned().collect();
    let mut best: Option<Peak> = None;
    for scale in SCALES {
        let Some(p) = search(&owned, &coarse, file, scale) else { continue };
        let better = match best {
            None => true,
            Some(b) if scale == 1.0 => p.r > b.r,
            Some(b) => p.r > b.r + 0.02,
        };
        if better {
            best = Some(p);
        }
    }
    let p = best?;
    let shift = fine(&owned, file, p.scale, p.shift);
    let clear = p.r >= 0.12 && p.r - p.elsewhere >= 0.06 && p.r >= p.elsewhere * 1.6 && p.agree == owned.len();
    if !clear {
        return None;
    }
    Some(AudioMatch {
        scale: p.scale,
        shift,
        score: p.r,
        elsewhere: p.elsewhere,
        agree: p.agree,
    })
}

/// One stretch heard as the film plays, checked against the map followed: the shift (at the
/// map's speed there), within 8 s of the map's own, where the speech and the file's lines line
/// up best, or `None` when that isn't clear (few lines there, or other shifts nearly as good).
/// A port of VyseTV's `sound_sync.dart` `checkSpeech`.
pub fn check_speech(h: &Heard, lines: &[(f64, f64)], m: &SyncMap) -> Option<f64> {
    let (speed, expected) = m.part_at(h.start);
    let n = h.speech.len();
    let spoken = h.speech.iter().filter(|x| **x == 1).count();
    if spoken < 300 {
        return None; // (under three seconds of speech)
    }
    let lines_in = lines.iter().filter(|(a, _)| {
        let f = a * speed + expected;
        f >= h.start && f <= h.end()
    }).count();
    if lines_in < 6 {
        return None;
    }
    // Cosine of the two on/off patterns, a twentieth of a second at a time.
    let mut shifts: Vec<f64> = Vec::new();
    let mut scores: Vec<f64> = Vec::new();
    let mut covered = vec![0u8; n];
    let mut d = expected - 8.0;
    while d <= expected + 8.0 + 1e-9 {
        covered.fill(0);
        for &(a, b) in lines {
            let i0 = ((a * speed + d - h.start) * 100.0).floor() as isize;
            let i1 = ((b * speed + d - h.start) * 100.0).ceil() as isize;
            if i1 <= 0 || i0 >= n as isize {
                continue;
            }
            let lo = i0.max(0) as usize;
            let hi = (i1 as usize).min(n);
            for slot in covered.iter_mut().take(hi).skip(lo) {
                *slot = 1;
            }
        }
        let (mut both, mut cover) = (0usize, 0usize);
        for i in 0..n {
            if covered[i] == 1 {
                cover += 1;
                if h.speech[i] == 1 {
                    both += 1;
                }
            }
        }
        shifts.push(d);
        scores.push(if cover == 0 { 0.0 } else { both as f64 / ((spoken * cover) as f64).sqrt() });
        d += 0.05;
    }
    let mut best = 0usize;
    for i in 1..scores.len() {
        if scores[i] > scores[best] {
            best = i;
        }
    }
    let mut elsewhere = 0.0f64;
    for i in 0..scores.len() {
        if (shifts[i] - shifts[best]).abs() > 1.0 {
            elsewhere = elsewhere.max(scores[i]);
        }
    }
    if scores[best] < 0.4 || scores[best] < elsewhere * 1.15 {
        return None;
    }
    Some(shifts[best])
}

/// How far a subtitle may be off when it is placed by ear, either way.
const LISTEN_REACH: usize = 90; // seconds
/// Clear: the best place stands this many standard deviations above all the other places. Measured
/// on real and test sound: right answers reach 5 to 16, coincidences (a subtitle of another film,
/// too little speech yet) stay under 4.5.
const LISTEN_CLEAR: f64 = 5.0;

/// Progressive sync by ear for real films. Stretches heard one after another (from where the user
/// is watching) add up their evidence; the answer comes once the best place clearly stands out,
/// stayed the same with the last stretch and most stretches back it on their own. Built on a real
/// TV episode (speech under music and effects, a dub whose timing drifts a few seconds along the
/// episode): one short stretch on its own is right only about half the time. When the sound never
/// makes it clear, there is no answer: a wrong delay is worse than none.
pub struct Listener {
    lines: Vec<(f64, f64)>,
    heard: Vec<Heard>,
    /// Per frame rate in `SCALES`: the sum of each stretch's correlation at every shift.
    sums: Vec<Vec<f64>>,
    /// Each stretch's own correlation, per frame rate and shift (to see that most of them agree).
    own: Vec<Vec<Vec<f64>>>,
    last: Option<(usize, usize)>,
    /// What the last decision looked like (for the log).
    pub detail: String,
}

impl Listener {
    pub fn new(lines: Vec<(f64, f64)>) -> Self {
        Self { lines, heard: Vec::new(), sums: vec![vec![0.0; 2 * LISTEN_REACH * TENTHS + 1]; SCALES.len()], own: Vec::new(), last: None, detail: String::new() }
    }

    /// Stretches that counted (those with some speech in them).
    pub fn heard(&self) -> usize {
        self.heard.len()
    }

    /// Adds one stretch; `Some` once the place is clear.
    pub fn add(&mut self, spot: Heard) -> Option<AudioMatch> {
        let speaking = spot.speech.iter().filter(|x| **x > 0).count() as f64 / spot.speech.len().max(1) as f64;
        if spot.speech.len() < 500 || !(0.05..=0.97).contains(&speaking) || self.lines.is_empty() {
            return None; // silence, or sound that is speech all through: nothing to place it by
        }
        let v = tenths(&spot.speech);
        let n = v.len();
        let reach = LISTEN_REACH * TENTHS;
        let b0 = (spot.start * TENTHS as f64).round() as isize;
        let from = (b0 - reach as isize) as f64 / TENTHS as f64;
        let mut mine = vec![vec![0.0; 2 * reach + 1]; SCALES.len()];
        for (index, scale) in SCALES.iter().enumerate() {
            let lines = covered(&self.lines, *scale, from, n + 2 * reach, TENTHS);
            for lag in 0..=2 * reach {
                let start = 2 * reach - lag;
                mine[index][lag] = pearson(&v, &lines[start..start + n]);
                self.sums[index][lag] += mine[index][lag];
            }
        }
        self.own.push(mine);
        self.heard.push(spot);
        let count = self.heard.len() as f64;
        // The best frame rate: the file's own (1.0) unless another is clearly better, which takes
        // more evidence (seven rates are more chances for a coincidence).
        let mut best: Option<(usize, usize, f64)> = None;
        for (index, sum) in self.sums.iter().enumerate() {
            let top = (0..sum.len()).max_by(|a, b| sum[*a].total_cmp(&sum[*b])).unwrap_or(0);
            let r = sum[top] / count;
            let better = match best {
                None => true,
                Some((_, _, b)) => self.heard.len() >= 3 && r > b + 0.05,
            };
            if better {
                best = Some((index, top, r));
            }
        }
        let (index, top, r) = best?;
        let sum = &self.sums[index];
        let rest: Vec<f64> = sum.iter().enumerate().filter(|(i, _)| (*i as isize - top as isize).abs() > 25).map(|(_, x)| *x / count).collect();
        let elsewhere = rest.iter().copied().fold(-1.0f64, f64::max);
        // How far the best place stands out from all the others, in standard deviations.
        let mean = rest.iter().sum::<f64>() / rest.len().max(1) as f64;
        let spread = (rest.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / rest.len().max(1) as f64).sqrt();
        let z = if spread > 0.0 { (r - mean) / spread } else { 0.0 };
        let steady = self.last.is_some_and(|(i, t)| i == index && (t as isize - top as isize).abs() <= 3);
        self.last = Some((index, top));
        // Most stretches must find speech there on their own (near the place: the timing of a dub
        // drifts a little): a coincidence is carried by one or two of them.
        let backing = self
            .own
            .iter()
            .filter(|mine| (top.saturating_sub(10)..=(top + 10).min(2 * reach)).any(|lag| mine[index][lag] >= 0.08))
            .count();
        let backed = backing * 4 >= self.heard.len() * 3;
        self.detail = format!(
            "{} stretches: rate {:.5}, shift {:+.1} s, r {r:.3}, elsewhere {elsewhere:.3}, z {z:.1}, backed by {backing}",
            self.heard.len(),
            SCALES[index],
            (top as isize - reach as isize) as f64 / TENTHS as f64
        );
        if self.heard.len() < 3 || !steady || !backed || r < 0.1 || z < LISTEN_CLEAR {
            return None;
        }
        let scale = SCALES[index];
        let shift = fine(&self.heard, &self.lines, scale, (top as isize - reach as isize) as f64 / TENTHS as f64);
        Some(AudioMatch { scale, shift, score: r, elsewhere, agree: self.heard.len() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spoken_lines_skips_music_and_sound_descriptions() {
        let cues = vec![
            SyncCue { start_ms: 0, end_ms: 1000, text: "♪ music ♪".into() },
            SyncCue { start_ms: 1000, end_ms: 2000, text: "[door shuts]".into() },
            SyncCue { start_ms: 2000, end_ms: 3000, text: "Hello there".into() },
        ];
        assert_eq!(spoken_lines(&cues), vec![(2.0, 3.0)]);
    }

    #[test]
    fn fit_to_speech_finds_a_shift_from_two_spots() {
        // A file with a line every second; speech in the film is the same pattern moved by 2.5 s.
        // Irregular spacing, like real dialogue: a periodic pattern would match at many shifts.
        let mut file = Vec::new();
        let mut at = 0.0f64;
        let mut seed = 1u64;
        for _ in 0..50 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            at += 0.5 + ((seed >> 33) % 1500) as f64 / 1000.0; // 0.5..2.0 s, irregular
            file.push((at + 0.07, at + 0.42 + ((seed >> 13) % 250) as f64 / 1000.0));
        }
        let mut spots = Vec::new();
        for start in [0.0, 40.0] {
            let mut speech = vec![0u8; 2000]; // 20 s at 100 flags/s
            for (a, b) in &file {
                let from = ((a + 2.5 - start) * 100.0).round() as isize;
                let to = ((b + 2.5 - start) * 100.0).round() as isize;
                for idx in from.max(0)..to.min(speech.len() as isize) {
                    speech[idx as usize] = 1;
                }
            }
            spots.push(Heard { start, speech });
        }
        let found = fit_to_speech(&spots, &file).expect("a clear shift must be found");
        assert!((found.shift - 2.5).abs() < 0.15, "shift {}", found.shift);
    }
    /// A file made for 25 fps played on a 23.976 fps video: the speed is found along with the
    /// shift, so the lines stay in time to the end instead of drifting.
    #[test]
    fn finds_a_frame_rate_change_and_its_shift() {
        let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
        let mut file = Vec::new();
        let mut at = 5.0;
        while at < 2400.0 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            at += 0.6 + ((seed >> 33) % 2400) as f64 / 1000.0;
            let end = at + 0.5 + ((seed >> 11) % 1800) as f64 / 1000.0;
            file.push((at, end));
            at = end;
        }
        let scale = 25.0 / 23.976;
        let shift = -1.8;
        let mut spots = Vec::new();
        for start in [400.0, 1100.0, 1800.0] {
            let mut speech = vec![0u8; 4500];
            for (a, b) in &file {
                let from = ((a * scale + shift - start) * 100.0).round() as isize;
                let to = ((b * scale + shift - start) * 100.0).round() as isize;
                for idx in from.max(0)..to.min(speech.len() as isize) {
                    speech[idx as usize] = 1;
                }
            }
            spots.push(Heard { start, speech });
        }
        let found = fit_to_speech(&spots, &file).expect("a clear match must be found");
        assert!((found.scale - scale).abs() < 1e-9, "scale {}", found.scale);
        assert!((found.shift - shift).abs() < 0.15, "shift {}", found.shift);
    }

    fn irregular_lines(seed: u64, until: f64) -> Vec<(f64, f64)> {
        let mut seed = seed;
        let mut file = Vec::new();
        let mut at = 5.0;
        while at < until {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            at += 0.6 + ((seed >> 33) % 2400) as f64 / 1000.0;
            let end = at + 0.5 + ((seed >> 11) % 1800) as f64 / 1000.0;
            file.push((at, end));
            at = end;
        }
        file
    }

    fn stretch(lines: &[(f64, f64)], start: f64, scale: f64, shift: f64) -> Heard {
        let mut speech = vec![0u8; 3000];
        for (a, b) in lines {
            let from = ((a * scale + shift - start) * 100.0).round() as isize;
            let to = ((b * scale + shift - start) * 100.0).round() as isize;
            for idx in from.max(0)..to.min(speech.len() as isize) {
                speech[idx as usize] = 1;
            }
        }
        Heard { start, speech }
    }

    /// Stretches one after another add up; the answer needs three of them and a clear place.
    #[test]
    fn listener_finds_the_place_from_stretches_in_a_row() {
        let file = irregular_lines(0x9e37_79b9_7f4a_7c15, 2400.0);
        let mut listener = Listener::new(file.clone());
        let mut found = None;
        for k in 0..10 {
            found = listener.add(stretch(&file, 600.0 + 30.0 * k as f64, 1.0, 3.4));
            if found.is_some() {
                assert!(k >= 2, "answered after {} stretches", k + 1);
                break;
            }
        }
        let found = found.expect("a clear place");
        assert_eq!(found.scale, 1.0);
        assert!((found.shift - 3.4).abs() < 0.1, "shift {}", found.shift);
    }

    /// A stretch heard as the film plays is checked against the map followed: a shift a few
    /// seconds from the map's is found, the map's own shift agrees, another film's speech and
    /// silence say nothing.
    #[test]
    fn check_speech_finds_a_shift_near_the_maps_or_nothing() {
        let file = irregular_lines(0x9e37_79b9_7f4a_7c15, 4000.0);
        let map = SyncMap::single(1.0, 2.0);
        let moved = stretch(&file, 3000.0, 1.0, 5.0);
        let local = check_speech(&moved, &file, &map).expect("the moved shift");
        assert!((local - 5.0).abs() <= 0.2, "local {local}");
        let same = stretch(&file, 3000.0, 1.0, 2.0);
        let local = check_speech(&same, &file, &map).expect("the map's own shift");
        assert!((local - 2.0).abs() <= 0.2, "local {local}");
        let other = irregular_lines(0x2545_f491_4f6c_dd1d, 4000.0);
        let heard_other = stretch(&other, 3000.0, 1.0, 0.0);
        assert_eq!(check_speech(&heard_other, &file, &map), None);
        let silence = Heard { start: 3000.0, speech: vec![0u8; 3000] };
        assert_eq!(check_speech(&silence, &file, &map), None);
    }

    /// The speech of another film never gives an answer.
    #[test]
    fn listener_refuses_another_film() {
        let film = irregular_lines(0x2545_f491_4f6c_dd1d, 2400.0);
        let file = irregular_lines(0x1234_5678_9abc_def1, 2400.0);
        let mut listener = Listener::new(file);
        for k in 0..10 {
            assert!(listener.add(stretch(&film, 600.0 + 30.0 * k as f64, 1.0, 0.0)).is_none(), "{}", listener.detail);
        }
    }
}
