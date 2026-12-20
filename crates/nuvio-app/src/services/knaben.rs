//! Built-in Knaben source: torrents for one title from `knaben.org`, searched from this device.
//!
//! Port of VyseTV's `lib/data/sources/knaben.dart` (GPL-3.0): the same JSON API with the search
//! page as fallback, the same queries (title, `s01`, `s01e03`) and the same rule for what counts
//! as the right title, season and episode. Nothing goes through a server: the app asks
//! `api.knaben.org` directly and the result is an ordinary torrent stream, so it plays through the
//! local P2P engine or the connected debrid provider like any addon source.

use nuvio_core::stream::{StreamBehaviorHints, StreamItem};
use regex::Regex;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Duration;

/// Addon id of the built-in group (it has no manifest; the sources screen only shows the name).
pub const ADDON_ID: &str = "builtin:knaben";
/// Addon name shown on the source cards and in the filters.
pub const ADDON_NAME: &str = "Knaben";

const API: &str = "https://api.knaben.org/v1";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/147.0.0.0 Safari/537.36";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const RESULT_SIZE: u32 = 60;
/// Knaben's category groups: TV, Movies, Anime.
const VIDEO_CATEGORIES: [i64; 3] = [2_000_000, 3_000_000, 6_000_000];

fn push_unique(out: &mut Vec<String>, value: String) {
    if !out.iter().any(|existing| existing == &value) {
        out.push(value);
    }
}

/// What the Sources screen asks Knaben for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    pub title: String,
    /// Other spellings of the title worth asking for (Franco, folded, elCinema English).
    pub alt_titles: Vec<String>,
    pub series: bool,
    pub year: Option<i32>,
    pub season: Option<i32>,
    pub episode: Option<i32>,
}

impl Query {
    /// `None` when there is nothing to search for (a title is required).
    pub fn new(
        title: &str,
        series: bool,
        year: Option<i32>,
        season: Option<i32>,
        episode: Option<i32>,
    ) -> Option<Self> {
        let title = title.trim();
        if title.is_empty() {
            return None;
        }
        Some(Self {
            title: title.to_string(),
            alt_titles: super::title_names::variants(title)
                .into_iter()
                .filter(|variant| variant != title)
                .collect(),
            series,
            year,
            season,
            episode,
        })
    }

    /// Builds the query from one playback item: films are searched with their year, episodes as
    /// `s01e03` and `s01` so single episodes and season packs both come back. `shorts`/`short`
    /// count as series, like VyseTV's `AddonTarget.isSeriesType`.
    pub fn from_playback(
        title: &str,
        content_type: &str,
        year: Option<i32>,
        season: Option<i32>,
        episode: Option<i32>,
    ) -> Option<Self> {
        let series = ["series", "shorts", "short"]
            .iter()
            .any(|kind| content_type.eq_ignore_ascii_case(kind))
            || season.is_some()
            || episode.is_some();
        Self::new(title, series, year, season, episode)
    }

    /// Title first, then its alternative spellings, deduplicated.
    pub fn bases(&self) -> Vec<String> {
        let mut bases = vec![self.title.trim().to_string()];
        for alt in &self.alt_titles {
            let alt = alt.trim();
            if !alt.is_empty() && !bases.iter().any(|base| base == alt) {
                bases.push(alt.to_string());
            }
        }
        bases
    }

    fn searches(&self) -> Vec<String> {
        let mut searches = Vec::new();
        if self.series {
            for title in self.bases().into_iter().take(4) {
                if let Some(season) = self.season {
                    if let Some(episode) = self.episode {
                        push_unique(&mut searches, format!("{title} s{season:02}e{episode:02}"));
                    }
                    push_unique(&mut searches, format!("{title} s{season:02}"));
                } else {
                    push_unique(&mut searches, title.clone());
                }
                // Knaben matches every token of the query, so a release under a longer or
                // differently-worded name (`Mehmed Fetihler Sultani`) is missed by the full
                // title but found by its first words; the filter checks season/episode after.
                let words: Vec<&str> = title.split_whitespace().collect();
                if words.len() > 1 {
                    push_unique(&mut searches, words[..2.min(words.len())].join(" "));
                }
                if words.len() > 2 {
                    push_unique(&mut searches, words[0].to_string());
                }
                if searches.len() >= 12 {
                    break;
                }
            }
        } else {
            for title in self.bases().into_iter().take(6) {
                match self.year {
                    Some(year) => {
                        push_unique(&mut searches, format!("{title} {year}"));
                        push_unique(&mut searches, title);
                    }
                    None => push_unique(&mut searches, title),
                }
                if searches.len() >= 12 {
                    break;
                }
            }
        }
        searches
    }
}

/// One torrent Knaben found.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Hit {
    name: String,
    info_hash: String,
    bytes: Option<i64>,
    seeders: u32,
    trackers: Vec<String>,
}

fn client() -> Result<&'static reqwest::Client, String> {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client);
    }
    let client = nuvio_core::net::http_client().map_err(|error| error.to_string())?;
    Ok(CLIENT.get_or_init(|| client))
}

/// Torrents for the query, best seeded first, as ordinary torrent streams.
pub async fn search(query: &Query) -> Result<Vec<StreamItem>, String> {
    let client = client()?;
    let requests = query.searches();
    let mut handles = Vec::with_capacity(requests.len());
    for request in requests {
        let client = client.clone();
        handles.push(crate::spawn(
            async move { query_one(&client, &request).await },
        ));
    }
    let mut hits: Vec<Hit> = Vec::new();
    let mut last_error: Option<String> = None;
    for handle in handles {
        match handle.await {
            Ok(Ok(found)) => hits.extend(found),
            Ok(Err(error)) => last_error = Some(error),
            Err(_) => last_error = Some("انقطع طلب Knaben.".to_string()),
        }
    }
    if hits.is_empty() {
        if let Some(error) = last_error {
            return Err(error);
        }
    }
    Ok(streams_for(query, hits))
}

/// One search: Knaben's JSON API first (exact sizes, no page layout to break on), and the
/// search page when the API cannot be reached at all — the same fallback VyseTV keeps.
async fn query_one(client: &reqwest::Client, query: &str) -> Result<Vec<Hit>, String> {
    match query_api(client, query).await {
        Ok(hits) => Ok(hits),
        Err(api_error) => query_page(client, query).await.map_err(|_| api_error),
    }
}

async fn query_page(client: &reqwest::Client, query: &str) -> Result<Vec<Hit>, String> {
    let url = format!(
        "https://knaben.org/search/{}/0/1/seeders",
        percent_encode(query)
    );
    let response = tokio::time::timeout(
        REQUEST_TIMEOUT,
        client.get(&url).header("User-Agent", USER_AGENT).send(),
    )
    .await
    .map_err(|_| "انتهت مدة طلب Knaben.".to_string())?
    .map_err(|error| format!("تعذّر الاتصال بـ Knaben: {error}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("رفض Knaben الطلب (HTTP {}).", status.as_u16()));
    }
    let payload = response
        .text()
        .await
        .map_err(|error| format!("تعذّر قراءة جواب Knaben: {error}"))?;
    Ok(parse_html(&payload))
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

async fn query_api(client: &reqwest::Client, query: &str) -> Result<Vec<Hit>, String> {
    let body = serde_json::json!({
        "query": query,
        "search_field": "title",
        "order_by": "seeders",
        "order_direction": "desc",
        "size": RESULT_SIZE,
        "categories": VIDEO_CATEGORIES,
        "hide_unsafe": true,
        "hide_xxx": true,
    });
    // A body can occasionally arrive truncated (Knaben has done this under load); one retry turns
    // that into a slightly slower answer instead of an empty group.
    let mut last_error = String::new();
    for attempt in 0..2 {
        match fetch(client, &body).await {
            Ok(payload) => return Ok(parse_api(&payload)),
            Err(error) => last_error = error,
        }
        if attempt == 0 {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
    Err(last_error)
}

async fn fetch(client: &reqwest::Client, body: &Value) -> Result<String, String> {
    let response = tokio::time::timeout(
        REQUEST_TIMEOUT,
        client
            .post(API)
            .header("User-Agent", USER_AGENT)
            .header("Accept", "application/json")
            .json(body)
            .send(),
    )
    .await
    .map_err(|_| "انتهت مدة طلب Knaben.".to_string())?
    .map_err(|error| format!("تعذّر الاتصال بـ Knaben: {error}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("رفض Knaben الطلب (HTTP {}).", status.as_u16()));
    }
    response
        .text()
        .await
        .map_err(|error| format!("تعذّر قراءة جواب Knaben: {error}"))
}

/// The API's answer (`{"hits": [{title, hash, magnetUrl, bytes, seeders, categoryId}, …]}`).
fn parse_api(payload: &str) -> Vec<Hit> {
    let Ok(root) = serde_json::from_str::<Value>(payload) else {
        return Vec::new();
    };
    let Some(hits) = root.get("hits").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for hit in hits {
        let Some(name) = hit
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        let hash = hit
            .get("hash")
            .and_then(Value::as_str)
            .and_then(normalize_hash)
            .or_else(|| {
                hit.get("magnetUrl")
                    .and_then(Value::as_str)
                    .and_then(hash_from_magnet)
            });
        let Some(info_hash) = hash else {
            continue; // some entries only have a .torrent file
        };
        let categories: Vec<i64> = match hit.get("categoryId") {
            Some(Value::Array(items)) => items.iter().filter_map(Value::as_i64).collect(),
            Some(Value::Number(number)) => number.as_i64().into_iter().collect(),
            _ => Vec::new(),
        };
        if !categories.is_empty()
            && !categories
                .iter()
                .any(|category| is_video_category(*category))
        {
            continue;
        }
        out.push(Hit {
            name: name.to_string(),
            info_hash,
            bytes: hit
                .get("bytes")
                .and_then(Value::as_i64)
                .filter(|bytes| *bytes > 0),
            seeders: hit
                .get("seeders")
                .and_then(Value::as_i64)
                .unwrap_or(0)
                .max(0) as u32,
            trackers: hit
                .get("magnetUrl")
                .and_then(Value::as_str)
                .map(trackers_of)
                .unwrap_or_default(),
        });
    }
    out
}

/// The search page, read the way VyseTV (from PlayTorrio) reads it: one table row per torrent,
/// with the name, the magnet link, the size (third cell) and the seeders (fifth).
fn parse_html(payload: &str) -> Vec<Hit> {
    use scraper::{Html, Selector};
    let document = Html::parse_document(payload);
    let row_selector = match Selector::parse("table tbody tr") {
        Ok(selector) => selector,
        Err(_) => return Vec::new(),
    };
    let cell_selector = match Selector::parse("td") {
        Ok(selector) => selector,
        Err(_) => return Vec::new(),
    };
    let name_selector = match Selector::parse(".text-wrap.w-100 > a") {
        Ok(selector) => selector,
        Err(_) => return Vec::new(),
    };
    let text_of = |element: &scraper::ElementRef<'_>| {
        element
            .text()
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let mut out = Vec::new();
    for row in document.select(&row_selector) {
        let cells: Vec<String> = row
            .select(&cell_selector)
            .map(|cell| text_of(&cell))
            .collect();
        if cells.len() < 6 {
            continue;
        }
        let name = row
            .select(&name_selector)
            .next()
            .map(|link| text_of(&link))
            .unwrap_or_default();
        let magnet = row
            .descendent_elements()
            .filter_map(|element| element.value().attr("href"))
            .find(|href| href.starts_with("magnet:"))
            .unwrap_or("")
            .to_string();
        let Some(info_hash) = hash_from_magnet(&magnet) else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let category = cells[0].to_lowercase();
        const VIDEO_WORDS: [&str; 4] = ["movie", "tv", "anime", "video"];
        if !VIDEO_WORDS.iter().any(|word| category.contains(word))
            && category.chars().any(|c| c.is_ascii_lowercase())
        {
            continue; // music, books, software…
        }
        out.push(Hit {
            name,
            info_hash,
            bytes: bytes_of(&cells[2]),
            seeders: cells[4].replace(',', "").trim().parse().unwrap_or(0),
            trackers: trackers_of(&magnet),
        });
    }
    out
}

/// `"885.68 MB"` → bytes (decimal, like VyseTV's `bytesOf`).
fn bytes_of(text: &str) -> Option<i64> {
    static SIZE_RE: OnceLock<Regex> = OnceLock::new();
    let re = SIZE_RE.get_or_init(|| {
        Regex::new(r"(?i)(\d+(?:[.,]\d+)?)\s*(TB|TiB|GB|GiB|MB|MiB|KB|KiB)\b").expect("size regex")
    });
    let captures = re.captures(text)?;
    let number: f64 = captures[1].replace(',', ".").parse().ok()?;
    let multiplier = match captures[2].to_ascii_uppercase().chars().next() {
        Some('T') => 1e12,
        Some('G') => 1e9,
        Some('M') => 1e6,
        _ => 1e3,
    };
    Some((number * multiplier).round() as i64)
}

fn is_video_category(category: i64) -> bool {
    VIDEO_CATEGORIES.contains(&(category - category.rem_euclid(1_000_000)))
}

/// `magnet:?xt=urn:btih:<hash>` → the 40-hex hash (base32 magnets are converted).
fn hash_from_magnet(magnet: &str) -> Option<String> {
    let lower = magnet.trim().to_ascii_lowercase();
    let start = lower.find("urn:btih:")? + "urn:btih:".len();
    let value: String = magnet[start..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect();
    normalize_hash(&value)
}

fn normalize_hash(value: &str) -> Option<String> {
    let value = value.trim();
    if value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Some(value.to_ascii_lowercase());
    }
    if value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return base32_to_hex(value);
    }
    None
}

fn base32_to_hex(value: &str) -> Option<String> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut bits = 0u32;
    let mut buffer = 0u32;
    let mut out = String::with_capacity(40);
    for byte in value.to_ascii_uppercase().bytes() {
        let digit = ALPHABET.iter().position(|candidate| *candidate == byte)? as u32;
        buffer = (buffer << 5) | digit;
        bits += 5;
        while bits >= 4 {
            out.push(char::from_digit((buffer >> (bits - 4)) & 0xF, 16)?);
            bits -= 4;
        }
        buffer &= (1 << bits) - 1;
    }
    (out.len() == 40).then_some(out)
}

/// The trackers a magnet names (`&tr=…`), percent-decoded.
fn trackers_of(magnet: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in magnet.split(['?', '&']) {
        let Some(value) = part.strip_prefix("tr=") else {
            continue;
        };
        let tracker = percent_decode(value);
        if tracker.contains("://") && !out.iter().any(|existing| existing == &tracker) {
            out.push(tracker);
        }
    }
    out
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) =
                (hex_digit(bytes[index + 1]), hex_digit(bytes[index + 2]))
            {
                out.push(high * 16 + low);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Deduplicates, keeps the torrents matching the query and turns them into stream items.
fn streams_for(query: &Query, hits: Vec<Hit>) -> Vec<StreamItem> {
    let mut by_hash: HashMap<String, Hit> = HashMap::new();
    for hit in hits {
        by_hash
            .entry(hit.info_hash.clone())
            .and_modify(|existing| {
                if hit.seeders > existing.seeders {
                    *existing = hit.clone();
                }
            })
            .or_insert(hit);
    }
    let mut matching: Vec<Hit> = by_hash
        .into_values()
        .filter(|hit| matches_query(query, &hit.name).is_some())
        .collect();
    matching.sort_by(|a, b| b.seeders.cmp(&a.seeders));
    matching.into_iter().map(stream_of).collect()
}

fn stream_of(hit: Hit) -> StreamItem {
    let parsed = parse_name(&hit.name);
    let size = hit.bytes.and_then(size_label);
    let mut description = match size {
        Some(size) => format!("👤 {} · 💾 {size}", hit.seeders),
        None => format!("👤 {}", hit.seeders),
    };
    // A season pack (a season in the name, no episode) is marked like VyseTV's `knabenStream`.
    if parsed.season.is_some() && parsed.episode.is_none() && parsed.range.is_none() {
        description.push_str(" · Season pack");
    }
    // Do not put the torrent name in `behaviorHints.filename`: debrid file selection matches it
    // against the files INSIDE the torrent and gives up when none has that exact name. The release
    // name is the card title; season/episode (when parsed) let the provider pick the right file.
    StreamItem {
        name: Some(hit.name.clone()),
        title: Some(hit.name),
        description: Some(description),
        info_hash: Some(hit.info_hash),
        sources: hit
            .trackers
            .into_iter()
            .map(|tracker| format!("tracker:{tracker}"))
            .collect(),
        addon_name: ADDON_NAME.to_string(),
        addon_id: ADDON_ID.to_string(),
        stream_type: Some("torrent".to_string()),
        season: parsed.season.map(i64::from),
        episode: parsed.episode.map(i64::from),
        behavior_hints: StreamBehaviorHints {
            video_size: hit.bytes,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn size_label(bytes: i64) -> Option<String> {
    if bytes <= 0 {
        return None;
    }
    let value = bytes as f64;
    if value >= 1e9 {
        Some(format!("{:.1} GB", value / 1e9))
    } else {
        Some(format!("{:.0} MB", value / 1e6))
    }
}

// ---------------------------------------------------------------- title matching

/// The parts of a release name the filter needs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Parsed {
    title: String,
    year: Option<i32>,
    season: Option<i32>,
    episode: Option<i32>,
    range: Option<(i32, i32)>,
}

fn season_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\bS(\d{1,2})(?:E(\d{1,3})(?:[- ]?E?(\d{1,3}))?)?\b").expect("season regex")
    })
}

fn season_word_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\bseason[ ._-]*(\d{1,2})\b").expect("season word regex"))
}

fn cross_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\b(\d{1,2})x(\d{1,3})\b").expect("cross regex"))
}

fn year_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?:19\d{2}|20[0-3]\d)").expect("year regex"))
}

fn quality_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(?:2160p|1080p|720p|480p|576p|4k|uhd|bluray|blu-ray|brrip|bdrip|webrip|web-dl|webdl|hdtv|dvdrip|dvdscr|remux|x264|x265|h264|h265|hevc|avc|xvid|divx|aac|ac3|eac3|ddp|dts|truehd|atmos|10bit|8bit)\b",
        )
        .expect("quality regex")
    })
}

/// PlayTorrio's rule (through VyseTV): the release name has to parse to exactly this title; for a
/// show, a season in the name has to be this season and an episode this episode (a range counts
/// when the episode is inside it). `None` when the release is for something else.
fn matches_query(query: &Query, name: &str) -> Option<bool> {
    let parsed = parse_name(name);
    // Any spelling counts: the release may use the Franco or English form of an Arabic title.
    let has_latin_title = query.bases().iter().any(|base| !plain(base).is_empty());
    if has_latin_title && !super::title_names::title_matches(&query.bases(), &parsed.title) {
        return None;
    }
    if !query.series {
        if let (Some(wanted), Some(found)) = (query.year, parsed.year) {
            let numeric_title = query.title.chars().all(|c| c.is_ascii_digit());
            if !numeric_title && (found - wanted).abs() > 1 {
                return None;
            }
        }
        return Some(false);
    }
    if let (Some(wanted), Some(found)) = (query.season, parsed.season) {
        if wanted != found {
            return None;
        }
    }
    if let Some(wanted) = query.episode {
        if let Some(found) = parsed.episode {
            let in_range = parsed
                .range
                .is_some_and(|(start, end)| wanted >= start && wanted <= end);
            if found != wanted && !in_range {
                return None;
            }
        }
    }
    Some(parsed.episode.is_none() || parsed.range.is_some())
}

fn parse_name(name: &str) -> Parsed {
    let name = strip_extension(name.trim());
    let name = strip_leading_groups(name);
    let mut parsed = Parsed::default();
    let mut cut = name.len();

    if let Some(captures) = season_re().captures(name) {
        if let Some(whole) = captures.get(0) {
            cut = cut.min(whole.start());
        }
        let token = captures
            .get(0)
            .map(|m| m.as_str().to_ascii_lowercase())
            .unwrap_or_default();
        let rest = token.trim_start_matches(|c: char| !c.is_ascii_alphanumeric());
        if let Some(after) = rest.strip_prefix('s') {
            let (season, after) = take_digits(after);
            parsed.season = season.and_then(|value| value.parse().ok());
            if let Some(after) = after.strip_prefix('e') {
                let (episode, after) = take_digits(after);
                parsed.episode = episode.and_then(|value| value.parse().ok());
                let after = after.trim_start_matches(['-', ' ']);
                let after = after.strip_prefix('e').unwrap_or(after);
                if let (Some(start), Some(end)) = (
                    parsed.episode,
                    take_digits(after)
                        .0
                        .and_then(|value| value.parse::<i32>().ok()),
                ) {
                    if end > start {
                        parsed.range = Some((start, end));
                    }
                }
            }
        }
    } else if let Some(captures) = cross_re().captures(name) {
        if let Some(whole) = captures.get(0) {
            cut = cut.min(whole.start());
        }
        parsed.season = captures.get(1).and_then(|m| m.as_str().parse().ok());
        parsed.episode = captures.get(2).and_then(|m| m.as_str().parse().ok());
    } else if let Some(captures) = season_word_re().captures(name) {
        if let Some(whole) = captures.get(0) {
            cut = cut.min(whole.start());
        }
        parsed.season = captures.get(1).and_then(|m| m.as_str().parse().ok());
    }

    let mut year_cut: Option<usize> = None;
    for found in year_re().find_iter(name) {
        let before = name[..found.start()].chars().next_back();
        let after = name[found.end()..].chars().next();
        let bounded = before.map_or(true, |c| !c.is_ascii_alphanumeric())
            && after.map_or(true, |c| !c.is_ascii_alphanumeric());
        if !bounded {
            continue;
        }
        parsed.year = found.as_str().parse().ok();
        if name[..found.start()]
            .chars()
            .any(|c| c.is_ascii_alphanumeric())
        {
            year_cut = Some(found.start());
        }
    }
    if let Some(start) = year_cut {
        cut = cut.min(start);
    }
    if let Some(found) = quality_re().find(name) {
        cut = cut.min(found.start());
    }

    parsed.title = clean_title(&name[..cut.min(name.len())]);
    parsed
}

fn take_digits(value: &str) -> (Option<&str>, &str) {
    let end = value.bytes().take_while(u8::is_ascii_digit).count();
    if end == 0 {
        (None, value)
    } else {
        (Some(&value[..end]), &value[end..])
    }
}

fn strip_extension(name: &str) -> &str {
    let lower = name.to_ascii_lowercase();
    for extension in [
        ".mkv", ".mp4", ".avi", ".mov", ".wmv", ".m4v", ".ts", ".torrent",
    ] {
        if lower.ends_with(extension) {
            return &name[..name.len() - extension.len()];
        }
    }
    name
}

fn strip_leading_groups(mut name: &str) -> &str {
    loop {
        let trimmed = name.trim_start();
        let Some(rest) = trimmed.strip_prefix('[') else {
            return trimmed;
        };
        let Some(end) = rest.find(']') else {
            return trimmed;
        };
        name = &rest[end + 1..];
    }
}

fn clean_title(value: &str) -> String {
    let spaced: String = value
        .chars()
        .map(|c| if c == '.' || c == '_' { ' ' } else { c })
        .collect();
    let trimmed = spaced.trim_matches(|c: char| c.is_whitespace() || "-–—[](){}|+".contains(c));
    trimmed.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn plain(value: &str) -> String {
    super::title_names::plain_title(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(name: &str) -> Hit {
        Hit {
            name: name.to_string(),
            info_hash: format!("{:040x}", name.len()),
            bytes: Some(2_000_000_000),
            seeders: 10,
            trackers: vec!["udp://tracker.test:80/announce".into()],
        }
    }

    fn movie(title: &str, year: i32) -> Query {
        Query::new(title, false, Some(year), None, None).unwrap()
    }

    fn episode(title: &str, season: i32, episode: i32) -> Query {
        Query::new(title, true, None, Some(season), Some(episode)).unwrap()
    }

    #[test]
    fn parses_the_title_and_year_of_a_release() {
        let parsed = parse_name("The.Matrix.1999.1080p.BluRay.x264-GROUP.mkv");
        assert_eq!(parsed.title, "The Matrix");
        assert_eq!(parsed.year, Some(1999));
        assert_eq!(
            parse_name("[TGx] The Matrix (1999) 1080p").title,
            "The Matrix"
        );
        assert_eq!(parse_name("1917.2019.1080p.WEB-DL").title, "1917");
        assert_eq!(
            parse_name("Blade Runner 2049 2017 1080p").title,
            "Blade Runner 2049"
        );
    }

    #[test]
    fn parses_episodes_and_season_packs() {
        let parsed = parse_name("The.Last.of.Us.S01E03.1080p.WEB-DL");
        assert_eq!(parsed.title, "The Last of Us");
        assert_eq!((parsed.season, parsed.episode), (Some(1), Some(3)));
        assert_eq!(parsed.range, None);

        let parsed = parse_name("The.Last.of.Us.S01E03-E05.1080p");
        assert_eq!(parsed.range, Some((3, 5)));

        let parsed = parse_name("The.Last.of.Us.S01.COMPLETE.1080p");
        assert_eq!((parsed.season, parsed.episode), (Some(1), None));
        let _ = parsed;
        let pack = parse_name("The.Last.of.Us.Season 1 1080p");
        assert_eq!((pack.season, pack.episode), (Some(1), None));
    }

    #[test]
    fn keeps_the_right_movie_and_show_releases() {
        let query = movie("The Matrix", 1999);
        assert_eq!(
            matches_query(&query, "The.Matrix.1999.1080p.BluRay"),
            Some(false)
        );
        assert_eq!(
            matches_query(&query, "The.Matrix.Reloaded.2003.1080p"),
            None
        );
        assert_eq!(
            matches_query(&query, "The.Matrix.1-4.Pack.1999-2021.1080p"),
            None
        );

        let query = episode("The Last of Us", 1, 3);
        assert_eq!(
            matches_query(&query, "The.Last.of.Us.S01E03.1080p"),
            Some(false)
        );
        assert_eq!(matches_query(&query, "The.Last.of.Us.S01E04.1080p"), None);
        assert_eq!(
            matches_query(&query, "The.Last.of.Us.S01.1080p"),
            Some(true)
        );
        assert_eq!(
            matches_query(&query, "The.Last.of.Us.S01E03-E05.1080p"),
            Some(true)
        );
        assert_eq!(matches_query(&query, "The.Last.of.Us.S02E03.1080p"), None);
    }

    #[test]
    fn arabic_title_matches_its_franco_release_names() {
        let query = Query::from_playback("الحب الأول", "movie", Some(2024), None, None).unwrap();
        assert!(
            query.alt_titles.contains(&"Al Hb alawl".to_string()),
            "{:?}",
            query.alt_titles
        );
        // The voweled spelling a release actually uses matches by consonant skeleton.
        assert_eq!(
            matches_query(&query, "El.Hob.El.Awal.2024.1080p.WEB-DL"),
            Some(false)
        );
        assert_eq!(matches_query(&query, "Other.Movie.2024.1080p"), None);
    }

    #[test]
    fn pack_and_longer_release_names_match_by_tokens() {
        // Season packs are named without the tail of the title (`Al.Kabeer.S08...`).
        let query = Query::from_playback("El Kabeer Awi", "series", None, None, None).unwrap();
        assert_eq!(
            matches_query(&query, "Al.Kabeer.S08.1080p.YANGO.WEB-DL"),
            Some(true)
        );
        // A longer release name than the searched one (`Mehmed Fetihler Sultani`).
        let query = Query::from_playback("Mehmed", "series", None, Some(1), Some(1)).unwrap();
        assert_eq!(
            matches_query(&query, "Mehmed.Fetihler.Sultani.S01E01.1080p"),
            Some(false)
        );
        assert_eq!(
            matches_query(&query, "Mehmed.Fetihler.Sultani.S03E33.1080p"),
            None
        );
    }

    #[test]
    fn search_page_parses_like_vysetv() {
        let page = r#"<html><body><table><tbody>
          <tr>
            <td>Movies/HD</td>
            <td><span class="text-wrap w-100"><a href="/t/1">The.Matrix.1999.1080p.BluRay</a></span>
                <a href="magnet:?xt=urn:btih:d7a46713eaee18c746b3254b7d1492a50fd9d6ce&amp;tr=udp%3A%2F%2Ftracker.test%3A80%2Fannounce">magnet</a></td>
            <td>1.85 GB</td><td>2020</td><td>1,234</td><td>x</td>
          </tr>
          <tr>
            <td>Music</td>
            <td><span class="text-wrap w-100"><a href="/t/2">Some.Album.2020</a></span>
                <a href="magnet:?xt=urn:btih:0000000000000000000000000000000000000000">magnet</a></td>
            <td>120 MB</td><td>2020</td><td>9</td><td>x</td>
          </tr>
        </tbody></table></body></html>"#;
        let hits = parse_html(page);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "The.Matrix.1999.1080p.BluRay");
        assert_eq!(hits[0].seeders, 1234);
        assert_eq!(hits[0].bytes, Some(1_850_000_000));
        assert_eq!(hits[0].trackers, vec!["udp://tracker.test:80/announce"]);
        assert_eq!(bytes_of("885.68 MB"), Some(885_680_000));
        assert_eq!(bytes_of("no size here"), None);
    }

    #[test]
    fn shorts_are_series_like_vysetv() {
        let query = Query::from_playback("Some Short Drama", "shorts", None, None, None).unwrap();
        assert!(query.series);
        assert_eq!(
            query.searches(),
            vec![
                "Some Short Drama".to_string(),
                "Some Short".to_string(),
                "Some".to_string()
            ]
        );
    }

    #[test]
    fn api_answer_becomes_torrent_streams() {
        let payload = r#"{"hits":[
            {"title":"The.Matrix.1999.1080p","hash":"D7A46713EAEE18C746B3254B7D1492A50FD9D6CE","bytes":2000000000,"seeders":42,"categoryId":[2000000,3001000],"magnetUrl":"magnet:?xt=urn:btih:D7A46713EAEE18C746B3254B7D1492A50FD9D6CE&tr=udp%3A%2F%2Ftracker.test%3A80%2Fannounce"},
            {"title":"Music.Album.2020","hash":"0000000000000000000000000000000000000000","categoryId":[1000000]}
        ]}"#;
        let hits = parse_api(payload);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].trackers, vec!["udp://tracker.test:80/announce"]);
        let streams = streams_for(&movie("The Matrix", 1999), hits);
        assert_eq!(streams.len(), 1);
        assert_eq!(
            streams[0].info_hash.as_deref(),
            Some("d7a46713eaee18c746b3254b7d1492a50fd9d6ce")
        );
        assert_eq!(streams[0].behavior_hints.video_size, Some(2_000_000_000));
        assert!(streams[0].is_torrent());
        assert!(streams[0].client_resolve.is_none());
    }

    #[test]
    fn episode_stream_carries_season_and_episode_for_debrid_file_pick() {
        let payload = r#"{"hits":[{"title":"The.Last.of.Us.S01E03.1080p.WEB-DL","hash":"d7a46713eaee18c746b3254b7d1492a50fd9d6ce","bytes":2000000000,"seeders":10,"categoryId":[2000000]}]}"#;
        let streams = streams_for(&episode("The Last of Us", 1, 3), parse_api(payload));
        assert_eq!(streams.len(), 1);
        assert_eq!((streams[0].season, streams[0].episode), (Some(1), Some(3)));
        assert_eq!(streams[0].behavior_hints.filename, None);
    }

    #[test]
    fn duplicate_hashes_keep_the_best_seeded_copy() {
        let mut a = hit("The.Matrix.1999.1080p");
        a.seeders = 5;
        a.info_hash = "d7a46713eaee18c746b3254b7d1492a50fd9d6ce".into();
        let mut b = hit("The.Matrix.1999.2160p");
        b.seeders = 90;
        b.info_hash = a.info_hash.clone();
        let streams = streams_for(&movie("The Matrix", 1999), vec![a, b]);
        assert_eq!(streams.len(), 1);
        assert_eq!(streams[0].title.as_deref(), Some("The.Matrix.1999.2160p"));
        assert_eq!(streams[0].behavior_hints.filename, None);
    }
}
