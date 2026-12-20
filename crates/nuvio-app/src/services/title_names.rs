//! Alternative title spellings for one work, so indexers that catalog releases under Latin
//! names can find Arabic (and accented) titles: Arabic normalization, Arabizi (Franco)
//! transliteration with its usual variants, Latin diacritic folding, and the English name
//! from elCinema for Arabic titles. Follows the AtlasHub analysis of its `k9.a`/`k9.l`
//! helpers and `i9.f2` folding; every variant is only a search query, never displayed.

use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const MAX_VARIANTS: usize = 8;

/// True when the title contains Arabic-script letters.
pub fn contains_arabic(value: &str) -> bool {
    value
        .chars()
        .any(|c| ('\u{0600}'..='\u{06FF}').contains(&c))
}

/// Arabic normalization: no diacritics/tatweel, unified hamzas, `ى→ي`, `ة→ه`, spaces collapsed.
pub fn arabic_normalized(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\u{0640}' | '\u{064B}'..='\u{065F}' | '\u{0670}' | '\u{06D6}'..='\u{06ED}' => {}
            'ؤ' | 'أ' | 'إ' | 'ٱ' => out.push('ا'),
            'ى' => out.push('ي'),
            'ة' => out.push('ه'),
            _ => out.push(c),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn franco_char(c: char) -> Option<&'static str> {
    Some(match c {
        'ا' | 'أ' | 'ع' => "a",
        'إ' => "i",
        'آ' => "aa",
        'ب' => "b",
        'ت' | 'ط' => "t",
        'ث' => "th",
        'ج' => "j",
        'ح' => "h",
        'خ' => "kh",
        'د' => "d",
        'ذ' => "dh",
        'ر' => "r",
        'ز' => "z",
        'س' | 'ص' => "s",
        'ش' => "sh",
        'ض' => "d",
        'ظ' => "z",
        'غ' => "gh",
        'ف' => "f",
        'ق' => "q",
        'ك' => "k",
        'ل' => "l",
        'م' => "m",
        'ن' => "n",
        'ه' => "h",
        'و' => "w",
        'ي' => "ee",
        'ة' | 'ى' => "a",
        'ء' => "",
        'ئ' => "i",
        'ؤ' => "u",
        _ => return None,
    })
}

/// Arabizi (Franco) spellings of an Arabic title, in AtlasHub's variant order: the base form,
/// joined, hyphenated, `Al↔El`, and the common letter swaps (`ee→i`, `j→g`, `q→k`, `kh→k`,
/// `gh→g`, `w→wa`). Empty when the title has no Arabic letters.
pub fn franco_variants(value: &str) -> Vec<String> {
    if !contains_arabic(value) {
        return Vec::new();
    }
    let cleaned = arabic_normalized(value);
    let mut had_article = false;
    let body = match cleaned.strip_prefix("ال") {
        Some(rest) if !rest.trim().is_empty() => {
            had_article = true;
            rest.trim_start()
        }
        _ => cleaned.as_str(),
    };
    let mut transliterated = String::new();
    for c in body.chars() {
        if let Some(latin) = franco_char(c) {
            transliterated.push_str(latin);
        } else if c.is_alphanumeric() {
            transliterated.push(c);
        } else if c.is_whitespace() || matches!(c, '-' | '.' | '_') {
            transliterated.push(' ');
        }
    }
    let mut words: Vec<String> = transliterated
        .split_whitespace()
        .map(str::to_string)
        .collect();
    if words.is_empty() {
        return Vec::new();
    }
    if had_article {
        if let Some(first) = words.first_mut() {
            let mut capitalized = first.chars();
            if let Some(head) = capitalized.next() {
                let rest: String = capitalized.collect();
                *first = head.to_uppercase().collect::<String>() + &rest;
            }
        }
        words.insert(0, "Al".to_string());
    }
    let base = words.join(" ");
    let mut out: Vec<String> = Vec::new();
    let mut push = |candidate: String| {
        let candidate = candidate.trim().to_string();
        if !candidate.is_empty() && !out.iter().any(|existing| existing == &candidate) {
            out.push(candidate);
        }
    };
    push(base.clone());
    push(base.replace(' ', ""));
    push(base.replace(' ', "-"));
    if let Some(rest) = base.strip_prefix("Al ") {
        push(format!("El {rest}"));
    } else if let Some(rest) = base.strip_prefix("El ") {
        push(format!("Al {rest}"));
    }
    push(base.replace("ee", "i"));
    push(base.replace('j', "g"));
    push(base.replace('q', "k"));
    push(base.replace("kh", "k").replace("gh", "g"));
    push(base.replace('w', "wa"));
    out.truncate(MAX_VARIANTS);
    out
}

fn fold_char(c: char) -> Option<&'static str> {
    Some(match c.to_lowercase().next().unwrap_or(c) {
        'à'..='å' | 'ā' | 'ă' | 'ą' | 'ǎ' => "a",
        'æ' => "ae",
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => "c",
        'ď' | 'đ' | 'ð' => "d",
        'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => "e",
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => "g",
        'ĥ' | 'ħ' => "h",
        'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => "i",
        'ĵ' => "j",
        'ķ' => "k",
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => "l",
        'ñ' | 'ń' | 'ņ' | 'ň' | 'ŋ' => "n",
        'ò'..='ö' | 'ø' | 'ō' | 'ŏ' | 'ő' | 'ơ' => "o",
        'œ' => "oe",
        'ŕ' | 'ř' => "r",
        'ś' | 'ŝ' | 'ş' | 'š' => "s",
        'ß' => "ss",
        'ť' | 'ț' => "t",
        'þ' => "th",
        'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => "u",
        'ý' | 'ÿ' | 'ŷ' => "y",
        'ź' | 'ż' | 'ž' => "z",
        _ => return None,
    })
}

/// Lowercase Latin folding without diacritics (`Amélie` → `amelie`, `Kış` → `kis`).
pub fn latin_folded(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match fold_char(c) {
            Some(folded) => out.push_str(folded),
            None => out.extend(c.to_lowercase()),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Every spelling worth asking an indexer for, the title itself first, deduplicated.
pub fn variants(title: &str) -> Vec<String> {
    let title = title.trim();
    if title.is_empty() {
        return Vec::new();
    }
    let mut out = vec![title.to_string()];
    let mut push = |candidate: &str| {
        let candidate = candidate.trim();
        if !candidate.is_empty() && !out.iter().any(|existing| existing == candidate) {
            out.push(candidate.to_string());
        }
    };
    if contains_arabic(title) {
        let normalized = arabic_normalized(title);
        push(&normalized);
        for franco in franco_variants(title) {
            push(&franco);
        }
    }
    let folded = latin_folded(title);
    if !contains_arabic(title) && folded != title.to_lowercase() {
        push(&folded);
    }
    out.truncate(MAX_VARIANTS);
    out
}

/// Extra search spellings of an original-language title when it carries an appended English /
/// translated subtitle (`Kuma - The Other Wife` → also `Kuma`, `Leyla: Hayat...` → also `Leyla`):
/// release names usually use only the short original form.
pub fn original_title_forms(original: &str) -> Vec<String> {
    let original = original.trim();
    if original.is_empty() {
        return Vec::new();
    }
    let mut out = vec![original.to_string()];
    for separator in [" - ", " – ", ": ", ":"] {
        if let Some((head, _)) = original.split_once(separator) {
            let head = head.trim();
            if !head.is_empty() && !out.iter().any(|existing| existing == head) {
                out.push(head.to_string());
            }
        }
    }
    out
}

// ---------------------------------------------------------------- elCinema bridge

const ELCINEMA_BASE: &str = "https://elcinema.com";

fn elcinema_cache() -> &'static Mutex<HashMap<String, Vec<String>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Vec<String>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn elcinema_client() -> Result<&'static reqwest::Client, String> {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client);
    }
    let client = nuvio_core::net::http_client().map_err(|error| error.to_string())?;
    Ok(CLIENT.get_or_init(|| client))
}

async fn elcinema_get(client: &reqwest::Client, url: &str) -> Option<String> {
    let response = tokio::time::timeout(
        Duration::from_secs(8),
        client
            .get(url)
            .header("User-Agent", "Atlas/1.0")
            .header("Accept", "text/html")
            .send(),
    )
    .await
    .ok()?
    .ok()?;
    if !response.status().is_success() {
        return None;
    }
    response.text().await.ok()
}

/// English names of an Arabic title from elCinema (search page → work page `<title>`), best
/// first, at most two. Empty for non-Arabic titles, offline, or no match.
pub async fn elcinema_names(title: &str) -> Vec<String> {
    if !contains_arabic(title) {
        return Vec::new();
    }
    let key = arabic_normalized(title);
    if let Some(names) = elcinema_cache()
        .lock()
        .expect("elcinema cache")
        .get(&key)
        .cloned()
    {
        return names;
    }
    let names = tokio::time::timeout(Duration::from_secs(10), elcinema_names_uncached(title))
        .await
        .unwrap_or_default();
    elcinema_cache()
        .lock()
        .expect("elcinema cache")
        .insert(key, names.clone());
    names
}

async fn elcinema_names_uncached(title: &str) -> Vec<String> {
    let Ok(client) = elcinema_client() else {
        return Vec::new();
    };
    let client = client.clone();
    let search_url = format!("{ELCINEMA_BASE}/search/?q={}", percent_encode(title));
    let Some(page) = elcinema_get(&client, &search_url).await else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    // elCinema search also returns unrelated works with similar Arabic names; only keep a
    // name whose skeleton matches the searched title's own Franco forms.
    let franco = franco_variants(title);
    for id in work_ids(&page).into_iter().take(3) {
        let url = format!("{ELCINEMA_BASE}/en/work/{id}/");
        let Some(work) = elcinema_get(&client, &url).await else {
            continue;
        };
        if let Some(name) = english_name_of(&work) {
            if !title_matches(&franco, &name) {
                continue;
            }
            if !out.iter().any(|existing| existing == &name) {
                out.push(name);
            }
        }
        if out.len() >= 2 {
            break;
        }
    }
    out
}

/// Work ids of a search page, in order, deduplicated.
pub fn work_ids(page: &str) -> Vec<String> {
    static WORK_RE: OnceLock<Regex> = OnceLock::new();
    let re = WORK_RE.get_or_init(|| Regex::new(r"/work/(\d+)").expect("work regex"));
    let mut seen = HashSet::new();
    re.captures_iter(page)
        .filter_map(|captures| captures.get(1).map(|value| value.as_str().to_string()))
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

/// The English name segment of a work page `<title>`: the segment with the most Latin letters
/// that is neither a year nor a kind word (`Movie`, `Series`, …).
pub fn english_name_of(page: &str) -> Option<String> {
    static TITLE_RE: OnceLock<Regex> = OnceLock::new();
    let re = TITLE_RE
        .get_or_init(|| Regex::new(r"(?is)<title[^>]*>(.*?)</title>").expect("title regex"));
    let raw = re.captures(page)?.get(1)?.as_str();
    let title = quick_xml::escape::unescape(raw)
        .map(|value| value.into_owned())
        .unwrap_or_else(|_| raw.to_string());
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let title = title
        .replace(" - ", "|")
        .replace(" – ", "|")
        .replace(" | ", "|");
    title
        .split('|')
        .map(str::trim)
        .filter(|segment| {
            let lower = segment.to_lowercase();
            !segment.is_empty()
                && !lower.contains("elcinema")
                && !lower.contains("watch online")
                && !lower.contains("showtimes")
                && !segment.starts_with(|c: char| c.is_ascii_digit())
                && segment.chars().filter(|c| c.is_ascii_alphabetic()).count() >= 2
                && !segment.chars().all(|c| c.is_ascii_digit())
                && !["movie", "series", "play", "program", "tv show"]
                    .iter()
                    .any(|kind| segment.eq_ignore_ascii_case(kind))
        })
        .max_by_key(|segment| segment.chars().filter(|c| c.is_ascii_alphabetic()).count())
        .map(|segment| {
            let segment = segment.trim();
            match segment.strip_suffix(')') {
                Some(without_paren) => match without_paren.rfind('(') {
                    Some(open)
                        if without_paren[open + 1..]
                            .chars()
                            .all(|c| c.is_ascii_digit()) =>
                    {
                        without_paren[..open].trim().to_string()
                    }
                    _ => segment.to_string(),
                },
                None => segment.to_string(),
            }
        })
}

/// Letters-and-digits-only lowercase form of a title, for exact comparisons.
pub fn plain_title(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Consonant skeleton tokens of a title: articles and stopwords dropped, AtlasHub's phonetic
/// replacements applied, vowels removed, repeated consonants compressed.
pub fn skeleton_tokens(value: &str) -> Vec<String> {
    const STOP: [&str; 10] = ["the", "a", "an", "of", "and", "les", "de", "la", "al", "el"];
    let mut tokens: Vec<String> = Vec::new();
    for token in value
        .split(|c: char| !c.is_alphanumeric())
        .filter(|token| !token.is_empty())
    {
        // Fold Latin diacritics first so Turkish originals (`Muhtemel Aşk`, `Uzak Şehir`)
        // match the ASCII release spellings (`Muhtemel.Ask`, `Uzak.Sehir`).
        let mut token = latin_folded(token);
        for (from, to) in [
            ("ph", "f"),
            ("kh", "k"),
            ("gh", "g"),
            ("sh", "s"),
            ("ch", "s"),
            ("th", "t"),
            ("dh", "d"),
            ("ou", "o"),
            ("oo", "o"),
            ("ow", "o"),
            ("ee", "i"),
            ("ei", "i"),
            ("ie", "i"),
            ("ey", "i"),
            ("ah", "a"),
            ("aa", "a"),
        ] {
            token = token.replace(from, to);
        }
        token = token
            .chars()
            .map(|c| match c {
                'q' | 'c' => 'k',
                'j' => 'g',
                'u' => 'o',
                'y' => 'i',
                other => other,
            })
            .collect();
        if token.len() > 4 {
            if let Some(rest) = token
                .strip_prefix("al")
                .or_else(|| token.strip_prefix("el"))
            {
                token = rest.to_string();
            }
        }
        if STOP.contains(&token.as_str()) {
            continue;
        }
        let mut skeleton_token = String::new();
        let mut previous: Option<char> = None;
        for c in token.chars().filter(|c| !"aeiou".contains(*c)) {
            if Some(c) != previous {
                skeleton_token.push(c);
            }
            previous = Some(c);
        }
        if !skeleton_token.is_empty() {
            tokens.push(skeleton_token);
        }
    }
    tokens
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut current = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            current.push(
                (previous[j + 1] + 1)
                    .min(current[j] + 1)
                    .min(previous[j] + usize::from(ca != cb)),
            );
        }
        previous = current;
    }
    previous[b.len()]
}

fn fuzzy_token(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let longest = a.chars().count().max(b.chars().count());
    let allowed = if longest >= 6 {
        2
    } else if longest >= 4 {
        1
    } else {
        0
    };
    allowed > 0 && edit_distance(a, b) <= allowed
}

/// Whether `short` is the start of `long`, token by token and in order (fuzzy per token).
fn ordered_prefix(short: &[String], long: &[String]) -> bool {
    !short.is_empty()
        && short.len() <= long.len()
        && short
            .iter()
            .zip(long)
            .all(|(left, right)| fuzzy_token(left, right))
}

/// Whether the wanted and release skeleton tokens cover each other from the start: `El Kabeer`
/// packs match a search for `El Kabeer Awi` and `Mehmed` matches `Mehmed Fetihler Sultani`.
/// Tokens later in an unrelated title (`Game` inside `The Root of The Game`) do not count.
pub fn skeleton_covers(wanted: &[String], release: &[String]) -> bool {
    if wanted.is_empty() || release.is_empty() {
        return false;
    }
    ordered_prefix(wanted, release) || ordered_prefix(release, wanted)
}

/// Whether a release-name token is a technical marker, not part of the work's title.
fn is_technical_token(token: &str) -> bool {
    if token.chars().any(|c| c.is_ascii_digit()) {
        return true;
    }
    matches!(
        token,
        "web"
            | "webdl"
            | "webrip"
            | "web-dl"
            | "bluray"
            | "blu"
            | "ray"
            | "brrip"
            | "hdtv"
            | "hdrip"
            | "dvdrip"
            | "hevc"
            | "avc"
            | "xvid"
            | "aac"
            | "ddp"
            | "dd"
            | "complete"
            | "season"
            | "episode"
            | "series"
            | "mkv"
            | "mp4"
    )
}

fn title_word_tokens(value: &str) -> Vec<String> {
    value
        .split(|c: char| !c.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Audio/language qualifiers which follow a release title (`Arabic`, `Dubbed`, `DUAL`, …).
fn is_audio_qualifier(token: &str) -> bool {
    matches!(
        token,
        "arabic"
            | "turkish"
            | "english"
            | "french"
            | "spanish"
            | "german"
            | "italian"
            | "hindi"
            | "urdu"
            | "persian"
            | "farsi"
            | "korean"
            | "japanese"
            | "chinese"
            | "russian"
            | "portuguese"
            | "latin"
            | "dual"
            | "multi"
            | "dub"
            | "dubbed"
            | "sub"
            | "subs"
            | "subbed"
            | "subtitle"
            | "subtitles"
            | "audio"
    )
}

/// The words of a release before its first technical marker (`S01E01`, `1080p`, `WEB-DL`, …):
/// the actual title part, used to reject a one-word title matching a longer different work.
/// Trailing audio/language qualifiers are dropped, while a title word such as `English` in
/// `The English Game` stays part of the title and keeps that other work from matching `The Game`.
fn release_title_tokens(value: &str) -> Vec<String> {
    let mut out = Vec::new();
    for lower in title_word_tokens(value) {
        if is_technical_token(&lower) {
            break;
        }
        out.push(lower);
    }
    while out.last().is_some_and(|token| is_audio_qualifier(token)) {
        out.pop();
    }
    out
}

/// Whether a release name can be the searched title: exact plain match with any spelling, or
/// a consonant-skeleton match aligned from the start (Franco vs voweled names, packs without
/// the title's tail).
pub fn title_matches(bases: &[String], release_title: &str) -> bool {
    let plain_release = plain_title(release_title);
    if bases.iter().any(|base| {
        let plain = plain_title(base);
        !plain.is_empty() && plain == plain_release
    }) {
        return true;
    }
    let leading_tokens = release_title_tokens(release_title);
    let leading = skeleton_tokens(&leading_tokens.join(" "));
    if leading.is_empty() {
        return false;
    }
    bases.iter().any(|base| {
        let wanted = skeleton_tokens(base);
        let raw_wanted = title_word_tokens(base);
        if wanted.is_empty() || raw_wanted.is_empty() {
            return false;
        }
        // A one-word title (`Kuma`, `Yalan`) starts the release, but a repeated-word title
        // (`Kuma Kuma Kuma Bear`) is a different work. `Arabic`/`Dubbed` and episode/quality
        // markers are stripped before counting; `Mehmed` still matches `Mehmed Fetihler Sultani`.
        if wanted.len() == 1 {
            if leading.first() != Some(&wanted[0]) {
                return false;
            }
            // An article made the skeleton one token (`The Game` → `gm`): it must be the whole
            // release title, not the first words of another title (`The Root of The Game`).
            if raw_wanted.len() > 1 {
                return leading.len() == 1;
            }
            return leading.iter().filter(|token| *token == &wanted[0]).count() == 1;
        }
        // A multi-word title (`The Game`, `Raya and Sakina`) must cover the release title from
        // its start: a longer release that only begins with those words is a different work
        // (`The Game You Never Play Alone`). A season pack may still omit the tail.
        if raw_wanted.len() > 1 && leading.len() > wanted.len() {
            return false;
        }
        skeleton_covers(&wanted, &leading)
    })
}

/// Season/episode/year parsed from a release name (`S02E01`, a `S02` pack, a year).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReleaseTiming {
    pub season: Option<i64>,
    pub episode: Option<i64>,
    pub year: Option<i32>,
}

/// Parses timing markers out of a release/file name, concatenated or dotted alike.
pub fn parse_release_timing(text: &str) -> ReleaseTiming {
    static EPISODE_RE: OnceLock<Regex> = OnceLock::new();
    static SEASON_RE: OnceLock<Regex> = OnceLock::new();
    static YEAR_RE: OnceLock<Regex> = OnceLock::new();
    let episode_re = EPISODE_RE.get_or_init(|| {
        Regex::new(r"(?i)[Ss](\d{1,2})[._-]?[Ee](\d{1,3})").expect("episode regex")
    });
    let season_re = SEASON_RE.get_or_init(|| {
        Regex::new(r"(?i)(?:^|[^A-Za-z0-9])[Ss](\d{1,2})(?:[^Ee0-9]|$)").expect("season regex")
    });
    let year_re = YEAR_RE.get_or_init(|| {
        Regex::new(r"(?:^|[^0-9])((?:19|20)\d{2})(?:[^0-9]|$)").expect("year regex")
    });
    let mut timing = ReleaseTiming::default();
    if let Some(captures) = episode_re.captures(text) {
        timing.season = captures
            .get(1)
            .and_then(|value| value.as_str().parse().ok());
        timing.episode = captures
            .get(2)
            .and_then(|value| value.as_str().parse().ok());
    } else if let Some(captures) = season_re.captures(text) {
        timing.season = captures
            .get(1)
            .and_then(|value| value.as_str().parse().ok());
    }
    timing.year = year_re
        .captures(text)
        .and_then(|captures| captures.get(1))
        .and_then(|value| value.as_str().parse().ok());
    timing
}

/// Whether a release's timing can be the requested episode: a pack (season only) counts for
/// its season, and a release with no timing markers is never rejected on timing alone.
pub fn timing_matches(
    timing: &ReleaseTiming,
    season: Option<i64>,
    episode: Option<i64>,
    year: Option<i32>,
) -> bool {
    if let (Some(wanted), Some(found)) = (season, timing.season) {
        if wanted != found {
            return false;
        }
    }
    if let (Some(wanted), Some(found)) = (episode, timing.episode) {
        if wanted != found {
            return false;
        }
    }
    if let (Some(wanted), Some(found)) = (year, timing.year) {
        if (found - wanted).abs() > 1 {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arabic_is_normalized() {
        assert_eq!(arabic_normalized("الأَوَّلــ"), "الاول");
        assert_eq!(arabic_normalized("مدرسة"), "مدرسه");
        assert_eq!(arabic_normalized("  الحب   الأول "), "الحب الاول");
    }

    #[test]
    fn franco_variants_of_an_arabic_title() {
        // The letter map is consonant-faithful: Arabic script carries few short vowels, so the
        // base form is `Al Hb alawl`; the joined/hyphenated and El-swap forms are generated too.
        let variants = franco_variants("الحب الأول");
        assert!(
            variants.contains(&"Al Hb alawl".to_string()),
            "{variants:?}"
        );
        assert!(variants.contains(&"El Hb alawl".to_string()));
        assert!(variants.contains(&"AlHbalawl".to_string()));
        assert!(variants.contains(&"Al-Hb-alawl".to_string()));
        assert!(franco_variants("Plain English").is_empty());
    }

    #[test]
    fn latin_titles_fold_diacritics() {
        assert_eq!(latin_folded("Amélie"), "amelie");
        assert_eq!(latin_folded("Kış Uykusu"), "kis uykusu");
        assert!(variants("Amélie").contains(&"amelie".to_string()));
        assert_eq!(variants("Steps"), vec!["Steps".to_string()]);
    }

    #[test]
    fn unrelated_releases_do_not_match_the_title() {
        let bases = vec!["Raya and Sakina".to_string()];
        assert!(title_matches(&bases, "Raya.And.Sakina.1982.480p.NF.WEB-DL"));
        assert!(!title_matches(
            &bases,
            "Baahubali.2.The.Conclusion.Hindi.Version.2017.1080p"
        ));
        assert!(!title_matches(
            &bases,
            "The.Inside.Line.2025.2026.S01E02.1080p.STARZ"
        ));
        assert!(title_matches(
            &["Mehmed Fetihler Sultani".to_string()],
            "Mehmed.Fetihler.Sultani.S01E01.1080p"
        ));
        // A single word must be the title itself: `Kuma` is not `Kuma Kuma Kuma Bear`, while
        // language tags (`Arabic Dubbed`) do not hide the real title.
        assert!(title_matches(
            &["Kuma".to_string()],
            "Kuma.S01E01.1080p.WEB-DL"
        ));
        assert!(!title_matches(
            &["Kuma".to_string()],
            "Kuma.Kuma.Kuma.Bear.S01E01.1080p.WEB-DL"
        ));
        assert!(title_matches(
            &["Yalan".to_string()],
            "Yalan.Arabic.Dubbed.S01E01.1080p.VIU.WEB-DL"
        ));
        // A token deep in the name sounding like the title (`Abyad` ≙ `Bad`) is not a match.
        assert!(!title_matches(
            &["Bad Day".to_string()],
            "Ahmar.Walla.Abyad.S01E08.Finale.2160p.SHAHID.WEB-DL"
        ));
        // `The Game` is an article plus one consonant skeleton: unrelated titles that merely
        // contain the word `Game` must not pass, while the real `The.Game.S01E01` release does.
        let the_game = vec!["The Game".to_string()];
        for unrelated in [
            "The.Incredible.Dr.Pol.Reindeer.Games.S01E01.1080p.STARZ.WEB-DL.AAC2.0.H.264-POWER.mkv",
            "The.Map.of.Longing.S01E01.Lucys.Game.1080p.NF.WEB-DL.DUAL.DDP5.1.Atmos.AV1-POWER.mkv",
            "The.Loyalty.Game.S01E01.Brain.1080p.AMZN.WEB-DL.DDP2.0.H.264-POWER.mkv",
            "The.Root.Of.The.Game.S01E01.The.Dream.2160p.NF.WEB-DL.DUAL.DDP5.1.Atmos.H.265-POWER.mkv",
            "The.Game.You.Never.Play.Alone.S01E01.2160p.NF.WEB-DL.DUAL.DDP5.1.H.265-POWER.mkv",
            "The.English.Game.S01E01.2160p.NF.WEB-DL.DDP5.1.H.265-POWER.mkv",
        ] {
            assert!(!title_matches(&the_game, unrelated), "{unrelated}");
        }
        assert!(title_matches(
            &the_game,
            "The.Game.S01E01.720p.SHAHID.WEB-DL.AAC2.0.H.264-MZABI.539652627"
        ));
        // Turkish diacritics fold to the ASCII release spelling.
        assert!(title_matches(
            &["Muhtemel Aşk".to_string()],
            "Muhtemel.Ask.S01E01.1080p.SHAHID.WEB-DL.DUAL.AAC2.0.H.264-POWER.mkv"
        ));
        assert!(title_matches(
            &["Uzak Şehir".to_string()],
            "Uzak.Sehir.S01E40.1080p.VOYO.WEB-DL.AAC2.0.H.264-playWEB.mkv"
        ));
    }

    #[test]
    fn original_title_forms_drop_appended_subtitles() {
        assert_eq!(
            original_title_forms("Kuma - The Other Wife"),
            vec!["Kuma - The Other Wife".to_string(), "Kuma".to_string()]
        );
        assert_eq!(
            original_title_forms("Leyla: Hayat..."),
            vec!["Leyla: Hayat...".to_string(), "Leyla".to_string()]
        );
        assert_eq!(original_title_forms("Yalan"), vec!["Yalan".to_string()]);
        assert!(original_title_forms("  ").is_empty());
    }

    #[test]
    fn release_timing_parses_packed_and_dotted_names() {
        let timing =
            parse_release_timing("El.Maddah.Ostouret.Al.Wadi.2022.S02E01.1080p.SHAHID.mkv");
        assert_eq!(
            timing,
            ReleaseTiming {
                season: Some(2),
                episode: Some(1),
                year: Some(2022)
            }
        );
        assert!(!timing_matches(&timing, Some(1), Some(1), None));
        assert!(timing_matches(&timing, Some(2), Some(1), None));
        let pack = parse_release_timing("Some.Show.S01.1080p.WEB-DL");
        assert_eq!((pack.season, pack.episode), (Some(1), None));
        assert!(timing_matches(&pack, Some(1), Some(3), None));
    }

    #[test]
    fn elcinema_pages_yield_the_english_name() {
        let search = r#"<a href="/en/work/123/"><img data-src="x.jpg"></a><a href="/en/work/123/">t</a><a href="/work/456/">"#;
        assert_eq!(work_ids(search), vec!["123".to_string(), "456".to_string()]);
        let work =
            "<html><head><title>Welad Rizk (2015) - Movie - elCinema.com</title></head></html>";
        assert_eq!(english_name_of(work).as_deref(), Some("Welad Rizk"));
        // The real elCinema format: "{Type} - {English name} - {year} Watch Online، …".
        let real = "<title>Movie - Welad Rizk - 2015 Watch Online، Video، Trailer، photos، Reviews، Showtimes</title>";
        assert_eq!(english_name_of(real).as_deref(), Some("Welad Rizk"));
    }
}
