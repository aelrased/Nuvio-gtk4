//! Subtitle sync by the words spoken in the film (heard by Whisper — see
//! `nuvio_app::whisper`), plus the cross-language bridge. A Rust port of VyseTV's
//! `word_sync.dart`.
//!
//! Two ways, tried in this order:
//!
//! - **Same language:** a pair of words heard one after the other, found one after the other
//!   in a line of the file, says where that line belongs. Pairs are far rarer than single
//!   words, so most say the same thing: the shift (and frame-rate speed) that the most pairs
//!   agree on wins. Each stretch heard gets its own shift as well, so a scene one release
//!   has and the other hasn't shows up as two parts of the map. Precise to a tenth of a
//!   second or so, and music under the dialogue does no harm.
//! - **Any language:** the words make up phrases (speech with no pause of more than 0.6 s),
//!   and the phrases are timed against the file's lines the way the video's own subtitles
//!   are timed ([`crate::autosync_map::fit_subtitles`]): only when people start to speak is
//!   compared.

use crate::autosync::SyncCue;
use crate::autosync_map::{fit_subtitles, AutoSyncKind, AutoSyncVerdict, Span};
use crate::sync_memory::{SyncMap, SyncPart};
use std::collections::HashMap;

/// A word heard in the film: when it starts and ends (film seconds), as it was heard, and how
/// sure the listener was (0..1).
#[derive(Debug, Clone, PartialEq)]
pub struct SpokenWord {
    pub start: f64,
    pub end: f64,
    pub text: String,
    pub sure: f64,
}

/// A stretch of the film listened to: where it starts and ends (film seconds), and its words.
#[derive(Debug, Clone, PartialEq)]
pub struct HeardWords {
    pub start: f64,
    pub end: f64,
    pub words: Vec<SpokenWord>,
    pub language: String,
}

/// Frame-rate mix-ups a release may have (1 first).
const SPEEDS: [f64; 7] = [1.0, 25.0 / 23.976, 23.976 / 25.0, 24.0 / 23.976, 23.976 / 24.0, 25.0 / 24.0, 24.0 / 25.0];
/// How far off a file may be, either way, in seconds.
const REACH: f64 = 180.0;
/// Pairs that agree are within this much of each other (word times are good to a few tenths).
const WINDOW: f64 = 0.8;

/// A word as compared: lower case, letters and digits only.
pub fn plain_word(w: &str) -> String {
    w.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

fn words_of(text: &str) -> Vec<String> {
    // Strip <tags> and {ass overrides}, then split.
    let mut cleaned = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '<' => {
                for n in chars.by_ref() {
                    if n == '>' {
                        break;
                    }
                }
                cleaned.push(' ');
            }
            '{' => {
                for n in chars.by_ref() {
                    if n == '}' {
                        break;
                    }
                }
                cleaned.push(' ');
            }
            _ => cleaned.push(c),
        }
    }
    cleaned.split_whitespace().map(plain_word).filter(|w| !w.is_empty()).collect()
}

fn cue_span(cue: &SyncCue) -> Span {
    (cue.start_ms as f64 / 1000.0, cue.end_ms as f64 / 1000.0)
}

/// The spoken lines of `cues`, as [`fit_subtitles`] takes them.
fn spans_of(cues: &[SyncCue]) -> Vec<Span> {
    cues.iter().filter(|cue| cue.end_ms > cue.start_ms && !words_of(&cue.text).is_empty()).map(cue_span).collect()
}

/// Where `cues`' lines belong, by the words heard in `heard`: by the words themselves when
/// they are the file's language, otherwise by when the phrases start.
pub fn fit_to_words(heard: &[HeardWords], cues: &[SyncCue]) -> AutoSyncVerdict {
    let same = fit_by_pairs(heard, cues);
    if same.kind == AutoSyncKind::Fits {
        return same;
    }
    let phrases = fit_by_phrases(heard, cues);
    if phrases.kind == AutoSyncKind::Fits {
        return phrases;
    }
    AutoSyncVerdict { kind: AutoSyncKind::Unclear, map: None, why: format!("words: {}; phrases: {}", same.why, phrases.why) }
}

/// A file in another language than the film's, timed through a `bridge` file in the film's
/// language: the bridge is fitted to the words heard (pairs of words: the only clear way),
/// its lines are put where they belong, all through the film, and `cues` are timed against
/// those lines as against the video's own subtitles (whole film at once). Only the timing of
/// the two files is compared, so any language works.
pub fn fit_through_bridge(heard: &[HeardWords], bridge: &[SyncCue], cues: &[SyncCue]) -> AutoSyncVerdict {
    let b = fit_by_pairs(heard, bridge);
    if b.kind != AutoSyncKind::Fits {
        return AutoSyncVerdict { kind: AutoSyncKind::Unclear, map: None, why: format!("bridge: {}", b.why) };
    }
    let map = b.map.clone().expect("fits carries a map");
    let mut placed: Vec<Span> = spans_of(bridge).iter().map(|&(s, e)| (map.film_at(s), map.film_at(e))).collect();
    placed.sort_by(|a, b2| a.0.total_cmp(&b2.0));
    if placed.is_empty() {
        return AutoSyncVerdict { kind: AutoSyncKind::Unclear, map: None, why: "bridge: no lines".into() };
    }
    let v = fit_subtitles(&placed, &spans_of(cues), &[(0.0, placed.last().unwrap().1 + 1.0)], true);
    AutoSyncVerdict { kind: v.kind, map: v.map, why: format!("bridge {map} ({}); then {}", b.why, v.why) }
}

/// By when phrases start: any language.
pub fn fit_by_phrases(heard: &[HeardWords], cues: &[SyncCue]) -> AutoSyncVerdict {
    let mut phrases: Vec<Span> = Vec::new();
    for h in heard {
        let mut open: Option<Span> = None;
        for w in &h.words {
            if let Some(current) = open {
                if w.start - current.1 <= 0.6 {
                    open = Some((current.0, current.1.max(w.end)));
                    continue;
                }
                phrases.push(current);
            }
            open = Some((w.start, w.end));
        }
        if let Some(current) = open {
            phrases.push(current);
        }
    }
    phrases.sort_by(|a, b| a.0.total_cmp(&b.0));
    let known: Vec<Span> = heard.iter().map(|h| (h.start, h.end)).collect();
    fit_subtitles(&phrases, &spans_of(cues), &known, false)
}

/// The pairs of the file's words, each at the time of its first word (spread evenly over its
/// line); a pair the file says over and over ("i know", "come on") says nothing about where.
fn pairs_of(cues: &[SyncCue]) -> HashMap<String, Vec<f64>> {
    let mut pairs: HashMap<String, Vec<f64>> = HashMap::new();
    for cue in cues {
        let (s, e) = cue_span(cue);
        if e <= s {
            continue;
        }
        let w = words_of(&cue.text);
        for k in 0..w.len().saturating_sub(1) {
            pairs.entry(format!("{} {}", w[k], w[k + 1])).or_default().push(s + (e - s) * k as f64 / w.len() as f64);
        }
    }
    pairs.retain(|_, at| at.len() <= 4);
    pairs
}

/// The shifts that the pairs heard in `h` give, at `speed`, within `reach` of `around`.
fn shifts_for(h: &HeardWords, pairs: &HashMap<String, Vec<f64>>, speed: f64, around: f64, reach: f64) -> Vec<f64> {
    let mut out = Vec::new();
    for k in 0..h.words.len().saturating_sub(1) {
        let a = plain_word(&h.words[k].text);
        let b = plain_word(&h.words[k + 1].text);
        if a.is_empty() || b.is_empty() || (a.chars().count() < 2 && b.chars().count() < 2) {
            continue;
        }
        if let Some(ats) = pairs.get(&format!("{a} {b}")) {
            for &at in ats {
                let d = h.words[k].start - at * speed;
                if (d - around).abs() <= reach {
                    out.push(d);
                }
            }
        }
    }
    out.sort_by(|x, y| x.total_cmp(y));
    out
}

/// The window of `sorted` shifts holding the most, and the most in any window two seconds or
/// more from it.
fn peak(sorted: &[f64]) -> (Vec<f64>, usize) {
    let (mut lo, mut top, mut top_at) = (0usize, 0usize, 0usize);
    for hi in 0..sorted.len() {
        while sorted[hi] - sorted[lo] > WINDOW {
            lo += 1;
        }
        if hi - lo + 1 > top {
            top = hi - lo + 1;
            top_at = lo;
        }
    }
    if top == 0 {
        return (Vec::new(), 0);
    }
    let inliers: Vec<f64> = sorted[top_at..top_at + top].to_vec();
    let centre = median(&inliers);
    let mut other = 0usize;
    lo = 0;
    for hi in 0..sorted.len() {
        while sorted[hi] - sorted[lo] > WINDOW {
            lo += 1;
        }
        if (sorted[lo] - centre).abs() > 2.0 && (sorted[hi] - centre).abs() > 2.0 {
            other = other.max(hi - lo + 1);
        }
    }
    (inliers, other)
}

fn median(xs: &[f64]) -> f64 {
    let mut sorted = xs.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let n = sorted.len();
    if n == 0 {
        return 0.0;
    }
    if n % 2 == 1 {
        sorted[n / 2]
    } else {
        (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
    }
}

/// A stretch's own answer: where its pairs agree, and the pairs that do.
struct Local {
    stretch: usize,
    shift: f64,
    inliers: Vec<f64>,
}

/// By pairs of words: the file's own language. Each stretch finds its own shift (clear when
/// three pairs or more agree on it, at least twice as many as on any other); the speed at which
/// the most stretches agree with each other wins (1 unless another is clearly better), and it
/// fits when two stretches or more agree (one alone when it is all there is, with six pairs).
fn fit_by_pairs(heard: &[HeardWords], cues: &[SyncCue]) -> AutoSyncVerdict {
    let pairs = pairs_of(cues);
    let mut best: Option<(f64, Vec<Local>, usize, usize)> = None; // speed, local, agree stretches, agreeing pairs
    for &speed in &SPEEDS {
        let mut local: Vec<Local> = Vec::new();
        for (i, h) in heard.iter().enumerate() {
            let (inliers, elsewhere) = peak(&shifts_for(h, &pairs, speed, 0.0, REACH));
            if inliers.len() >= 3 && inliers.len() >= 2 * elsewhere {
                let shift = median(&inliers);
                local.push(Local { stretch: i, shift, inliers });
            }
        }
        if local.is_empty() {
            continue;
        }
        // The most stretches that agree with one another, and their pairs.
        let (mut agree, mut agreeing) = (0usize, 0usize);
        for a in &local {
            let with_: Vec<&Local> = local.iter().filter(|b| (b.shift - a.shift).abs() <= 0.35).collect();
            let n: usize = with_.iter().map(|b| b.inliers.len()).sum();
            if with_.len() > agree || (with_.len() == agree && n > agreeing) {
                agree = with_.len();
                agreeing = n;
            }
        }
        let better = match &best {
            None => true,
            Some((_, _, best_agree, best_pairs)) => agree > *best_agree || (agree == *best_agree && agreeing as f64 > *best_pairs as f64 * (if speed == 1.0 { 1.0 } else { 1.25 })),
        };
        if better {
            best = Some((speed, local, agree, agreeing));
        }
    }
    let Some((speed, local, agree, pairs_count)) = best else {
        return AutoSyncVerdict { kind: AutoSyncKind::Unclear, map: None, why: "no stretch has pairs of words that agree".into() };
    };
    let why = format!("{agree} of {} stretches agree ({pairs_count} pairs), speed {speed:.4}", heard.len());
    let enough = if heard.len() == 1 { pairs_count >= 6 } else { agree >= 2 && pairs_count >= 6 };
    if !enough {
        return AutoSyncVerdict { kind: AutoSyncKind::Unclear, map: None, why };
    }
    match parts_map(&local, heard, speed) {
        Some(map) => AutoSyncVerdict { kind: AutoSyncKind::Fits, map: Some(map), why },
        None => AutoSyncVerdict { kind: AutoSyncKind::Unclear, map: None, why: format!("{why}: no parts") },
    }
}

/// The map: stretches in film order, those that agree (within 0.35 s) one after another
/// joined into a part, a part starting halfway between the last stretch of the part before and
/// its first. A stretch on its own that disagrees with neighbours that agree with each other
/// is let go as a stray, unless six pairs or more say so.
fn parts_map(local: &[Local], heard: &[HeardWords], speed: f64) -> Option<SyncMap> {
    let mut order: Vec<&Local> = local.iter().collect();
    order.sort_by(|a, b| heard[a.stretch].start.total_cmp(&heard[b.stretch].start));
    let mut keep: Vec<&Local> = Vec::new();
    for k in 0..order.len() {
        let me = order[k];
        let before = (k > 0).then(|| order[k - 1].shift);
        let after = (k + 1 < order.len()).then(|| order[k + 1].shift);
        let stray = me.inliers.len() < 6
            && before.is_some_and(|b| after.is_some_and(|a| (b - a).abs() <= 0.35 && (me.shift - b).abs() > 0.35));
        if !stray {
            keep.push(me);
        }
    }
    if keep.is_empty() {
        return None;
    }
    let mut parts: Vec<SyncPart> = Vec::new();
    let mut group: Vec<&Local> = vec![keep[0]];
    let mut from = -1e9;
    for k in 1..keep.len() {
        if (keep[k].shift - group.last().unwrap().shift).abs() <= 0.35 {
            group.push(keep[k]);
            continue;
        }
        let inliers: Vec<f64> = group.iter().flat_map(|l| l.inliers.iter().copied()).collect();
        parts.push(SyncPart { from_secs: from, speed, shift_secs: median(&inliers) });
        from = (heard[group.last().unwrap().stretch].end + heard[keep[k].stretch].start) / 2.0;
        group = vec![keep[k]];
    }
    let inliers: Vec<f64> = group.iter().flat_map(|l| l.inliers.iter().copied()).collect();
    parts.push(SyncPart { from_secs: from, speed, shift_secs: median(&inliers) });
    SyncMap::from_parts(parts)
}

/// One stretch heard as the film plays, checked against the map followed: the shift (at the
/// map's speed there) that most pairs of words agree on, within 8 s of the map's own, or
/// `None` when fewer than four pairs say the same.
pub fn check_words(h: &HeardWords, cues: &[SyncCue], m: &SyncMap) -> Option<f64> {
    let (speed, expected) = m.part_at(h.start);
    let (inliers, _) = peak(&shifts_for(h, &pairs_of(cues), speed, expected, 8.0));
    if inliers.len() < 4 {
        None
    } else {
        Some(median(&inliers))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u64);

    impl Rng {
        fn new(seed: u64) -> Self {
            Self(seed | 1)
        }
        fn next(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() * n as f64) as usize % n
        }
    }

    const VOCAB: [&str; 50] = [
        "the", "we", "you", "they", "it", "is", "was", "have", "go", "come", "back", "home", "ship", "station", "planet", "water",
        "time", "father", "daughter", "signal", "gravity", "engine", "dust", "corn", "farm", "launch", "orbit", "dock", "black",
        "hole", "data", "message", "years", "hours", "murph", "cooper", "brand", "mann", "tars", "case", "robot", "mission",
        "plan", "save", "world", "leave", "stay", "never", "always", "promise",
    ];

    /// A made-up film's lines: 400 lines over about 100 minutes.
    fn film(seed: u64) -> Vec<SyncCue> {
        let mut r = Rng::new(seed);
        let mut out = Vec::new();
        let mut t: f64 = 30.0;
        for _ in 0..400 {
            let n = 3 + r.below(7);
            let text = (0..n).map(|_| VOCAB[r.below(VOCAB.len())]).collect::<Vec<_>>().join(" ");
            let length: f64 = 0.3 * n as f64 + r.next();
            out.push(SyncCue { start_ms: (t * 1000.0).round() as i64, end_ms: ((t + length) * 1000.0).round() as i64, text });
            t += length + 2.0 + r.next() * 20.0;
        }
        out
    }

    fn hear(cues: &[SyncCue], from: f64, to: f64, film_at: &dyn Fn(f64) -> f64, seed: u64, missed: f64) -> HeardWords {
        let mut r = Rng::new(seed);
        let mut words = Vec::new();
        for cue in cues {
            let (s, e) = cue_span(cue);
            let w: Vec<&str> = cue.text.split(' ').collect();
            for (k, word) in w.iter().enumerate() {
                let at = film_at(s + (e - s) * k as f64 / w.len() as f64) + (r.next() - 0.5) * 0.3;
                if at < from || at > to {
                    continue;
                }
                if r.next() < missed {
                    continue;
                }
                words.push(SpokenWord { start: at, end: at + 0.25, text: if r.next() < 0.1 { "mumble".into() } else { word.to_string() }, sure: 0.8 });
            }
        }
        words.sort_by(|a, b| a.start.total_cmp(&b.start));
        HeardWords { start: from, end: to, words, language: "en".into() }
    }

    fn spots_heard(cues: &[SyncCue], truth: &dyn Fn(f64) -> f64, seed0: u64) -> Vec<HeardWords> {
        [600.0, 1900.0, 3300.0, 4700.0].iter().enumerate().map(|(i, &s)| hear(cues, s, s + 45.0, truth, seed0 + i as u64, 0.2)).collect()
    }

    #[test]
    fn a_shift_is_found_to_a_tenth_of_a_second() {
        let cues = film(7);
        let truth = |c: f64| c + 6.4;
        let heard = spots_heard(&cues, &truth, 1);
        let v = fit_to_words(&heard, &cues);
        assert_eq!(v.kind, AutoSyncKind::Fits, "{}", v.why);
        let map = v.map.unwrap();
        for cue in cues.iter().filter(|c| c.start_ms > 500_000 && c.start_ms < 5_000_000) {
            assert!((map.film_at(cue.start_ms as f64 / 1000.0) - truth(cue.start_ms as f64 / 1000.0)).abs() <= 0.15, "{}", v.why);
        }
    }

    #[test]
    fn another_frame_rate_is_found() {
        let cues = film(7);
        let scale = 25.0 / 23.976;
        let truth = |c: f64| c * scale - 2.0;
        let heard = spots_heard(&cues, &truth, 11);
        let v = fit_to_words(&heard, &cues);
        assert_eq!(v.kind, AutoSyncKind::Fits, "{}", v.why);
        let map = v.map.as_ref().unwrap();
        assert!((map.parts()[0].speed - scale).abs() < 1e-6, "{:?} {}", map.parts(), v.why);
        for cue in cues.iter().filter(|c| c.start_ms > 500_000 && c.start_ms < 4_500_000) {
            assert!((map.film_at(cue.start_ms as f64 / 1000.0) - truth(cue.start_ms as f64 / 1000.0)).abs() <= 0.2);
        }
    }

    #[test]
    fn a_scene_the_file_lacks_splits_the_map_in_two() {
        let cues = film(7);
        let truth = |c: f64| if c < 2600.0 { c + 1.0 } else { c + 4.5 };
        let heard = spots_heard(&cues, &truth, 21);
        let v = fit_to_words(&heard, &cues);
        assert_eq!(v.kind, AutoSyncKind::Fits, "{}", v.why);
        let map = v.map.unwrap();
        assert_eq!(map.parts().len(), 2, "{map}");
        assert!((map.film_at(700.0) - 701.0).abs() <= 0.2, "{map}");
        assert!((map.film_at(4000.0) - 4004.5).abs() <= 0.2, "{map}");
    }

    #[test]
    fn another_films_words_fit_nothing() {
        let cues = film(7);
        let other = film(99);
        let heard = spots_heard(&other, &|c| c, 31);
        let v = fit_to_words(&heard, &cues);
        assert_ne!(v.kind, AutoSyncKind::Fits, "{:?} {}", v.map, v.why);
    }

    #[test]
    fn another_language_is_timed_through_a_bridge() {
        let cues = film(7);
        let mut r = Rng::new(5);
        let mut spanish = Vec::new();
        for cue in &cues {
            let (s, e) = cue_span(cue);
            let j = (r.next() - 0.5) * 0.2;
            if r.next() < 0.1 && e - s > 1.2 {
                let m = (s + e) / 2.0;
                spanish.push(SyncCue { start_ms: ((s + 3.0 + j) * 1000.0).round() as i64, end_ms: ((m + 3.0) * 1000.0).round() as i64, text: "hola que tal".into() });
                spanish.push(SyncCue { start_ms: ((m + 3.1) * 1000.0).round() as i64, end_ms: ((e + 3.0) * 1000.0).round() as i64, text: "muy bien gracias".into() });
            } else {
                spanish.push(SyncCue { start_ms: ((s + 3.0 + j) * 1000.0).round() as i64, end_ms: ((e + 3.0 + j) * 1000.0).round() as i64, text: "hola que tal amigo".into() });
            }
        }
        let heard = spots_heard(&cues, &|c| c + 6.4, 51);
        assert_ne!(fit_to_words(&heard, &spanish).kind, AutoSyncKind::Fits);
        let v = fit_through_bridge(&heard, &cues, &spanish);
        assert_eq!(v.kind, AutoSyncKind::Fits, "{}", v.why);
        let map = v.map.unwrap();
        for cue in spanish.iter().filter(|c| c.start_ms > 100_000 && c.start_ms < 5_500_000) {
            let s = cue.start_ms as f64 / 1000.0;
            assert!((map.film_at(s) - (s + 3.4)).abs() <= 0.3, "at {s}: {} ({map})", v.why);
        }
    }

    #[test]
    fn one_stretch_checked_ahead() {
        let cues = film(7);
        let map = SyncMap::single(1.0, 2.0);
        let moved = hear(&cues, 3000.0, 3030.0, &|c| c + 5.0, 41, 0.1);
        assert!((check_words(&moved, &cues, &map).expect("a shift near the old one") - 5.0).abs() <= 0.15);
        let same = hear(&cues, 3000.0, 3030.0, &|c| c + 2.0, 42, 0.1);
        assert!((check_words(&same, &cues, &map).unwrap() - 2.0).abs() <= 0.15);
        let other = hear(&film(99), 3000.0, 3030.0, &|c| c, 43, 0.2);
        assert_eq!(check_words(&other, &cues, &map), None);
    }
}
