//! Easynews as a direct source: its own search API and POST-only NZB endpoint, used from this
//! device with the user's login. No server, no Newznab indexer and no bridge are needed.
//!
//! Search: `GET https://members.easynews.com/1.0/global5/search.html` with Basic auth and
//! `sS=5` (RSS 2.0). The engine only fetches NZB over HTTP, so this module runs a tiny local
//! relay that answers `GET /nzb/<token>` by POSTing to `2.0/api/dl-nzb` with the same login.

use base64::Engine;
use nuvio_core::client::AddonClient;
use nuvio_core::stream::{StreamBehaviorHints, StreamItem};
use nuvio_store::nextgen::AppStore;
use quick_xml::events::Event;
use quick_xml::reader::Reader;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io::Cursor;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const STORE_NAME: &str = "easynews-settings";
const SEARCH_URL: &str = "https://members.easynews.com/1.0/global5/search.html";
const NZB_URL: &str = "https://members.easynews.com/2.0/api/dl-nzb";
pub const ADDON_ID: &str = "builtin:easynews";
pub const ADDON_NAME: &str = "Easynews";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub enabled: bool,
    pub username: String,
    pub password: String,
    /// Skip files smaller than this (Easynews' own minimum is 100 MB).
    pub min_size_mb: i64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            username: String::new(),
            password: String::new(),
            min_size_mb: 100,
        }
    }
}

impl Settings {
    pub fn usable(&self) -> bool {
        self.enabled && !self.username.trim().is_empty() && !self.password.is_empty()
    }
}

fn all(store: &AppStore) -> BTreeMap<i64, Settings> {
    store.read(STORE_NAME).ok().flatten().unwrap_or_default()
}

pub fn settings(store: &AppStore, profile: i64) -> Settings {
    all(store).remove(&profile).unwrap_or_default()
}

pub fn set_settings(store: &AppStore, profile: i64, settings: Settings) -> Result<(), String> {
    let mut map = all(store);
    map.insert(profile, settings);
    store
        .write(STORE_NAME, &map)
        .map_err(|error| error.to_string())
}

fn push_unique(out: &mut Vec<String>, value: String) {
    if !out.iter().any(|existing| existing == &value) {
        out.push(value);
    }
}

/// What to ask Easynews for. Like Knaben, a show is searched as `s01e03` and `s01`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    pub title: String,
    /// Other spellings (Franco, folded, elCinema English) asked alongside the title.
    pub alt_titles: Vec<String>,
    pub series: bool,
    pub year: Option<i32>,
    pub season: Option<i32>,
    pub episode: Option<i32>,
}

impl Query {
    pub fn from_playback(
        title: &str,
        content_type: &str,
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
            series: !content_type.eq_ignore_ascii_case("movie")
                || season.is_some()
                || episode.is_some(),
            year,
            season,
            episode,
        })
    }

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
        let mut out = Vec::new();
        // Latin spellings first: releases are cataloged under them, and asking Easynews in
        // Arabic script first only wastes the (rate-limited) searches before the real one.
        let mut bases = self.bases();
        bases.sort_by_key(|base| super::title_names::contains_arabic(base));
        if self.series {
            for title in bases.into_iter().take(4) {
                if let Some(season) = self.season {
                    if let Some(episode) = self.episode {
                        push_unique(&mut out, format!("{title} s{season:02}e{episode:02}"));
                    }
                    push_unique(&mut out, format!("{title} s{season:02}"));
                } else {
                    push_unique(&mut out, title);
                }
                if out.len() >= 8 {
                    break;
                }
            }
        } else {
            for title in self.bases().into_iter().take(6) {
                match self.year {
                    Some(year) => {
                        push_unique(&mut out, format!("{title} {year}"));
                        push_unique(&mut out, title);
                    }
                    None => push_unique(&mut out, title),
                }
            }
        }
        out
    }
}

/// One video Easynews found. `id` is the self-contained token its NZB POST expects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub id: String,
    pub title: String,
    pub filename: String,
    pub size_bytes: i64,
    pub season: Option<i64>,
    pub episode: Option<i64>,
    pub year: Option<i32>,
}

pub async fn search(
    client: &AddonClient,
    settings: &Settings,
    query: &Query,
) -> Result<Vec<Hit>, String> {
    if !settings.usable() {
        return Ok(Vec::new());
    }
    let http = nuvio_core::net::http_client().map_err(|error| error.to_string())?;
    // Sequential, stopping at the first spelling that finds releases: Easynews answers a burst
    // of parallel searches with HTTP 429, and the first hit is the best one anyway.
    let mut hits = Vec::new();
    let mut last_error = None;
    for text in query.searches() {
        if !hits.is_empty() {
            break;
        }
        match query_one(
            http.clone(),
            &settings.username,
            &settings.password,
            &text,
            settings.min_size_mb.max(0),
        )
        .await
        {
            Ok(found) => {
                // A spelling that only finds other seasons/episodes (or years) does not stop
                // the search: the next spelling may name this exact episode.
                hits.extend(found.into_iter().filter(|hit| {
                    super::title_names::timing_matches(
                        &super::title_names::ReleaseTiming {
                            season: hit.season,
                            episode: hit.episode,
                            year: hit.year,
                        },
                        query.season.map(i64::from),
                        query.episode.map(i64::from),
                        if query.series { None } else { query.year },
                    ) && super::title_names::title_matches(&query.bases(), &hit.filename)
                }));
            }
            Err(error) => {
                if let Some(retry) = error.strip_prefix("RATE_LIMITED:") {
                    let secs: u64 = retry.parse().unwrap_or(3).min(8);
                    last_error = Some(format!("رفض Easynews الطلب (HTTP 429)."));
                    tokio::time::sleep(Duration::from_secs(secs)).await;
                } else {
                    last_error = Some(error);
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    if hits.is_empty() {
        if let Some(error) = last_error {
            return Err(error);
        }
    }
    let mut seen = std::collections::HashSet::new();
    hits.retain(|hit| seen.insert(hit.id.clone()));
    Ok(hits)
}

async fn query_one(
    http: reqwest::Client,
    user: &str,
    pass: &str,
    text: &str,
    min_mb: i64,
) -> Result<Vec<Hit>, String> {
    let response = tokio::time::timeout(
        Duration::from_secs(20),
        http.get(SEARCH_URL)
            .basic_auth(user, Some(pass))
            .query(&[
                ("gps", text),
                ("pby", "60"),
                ("sS", "5"),
                ("fty[]", "VIDEO"),
            ])
            .header("Accept", "application/rss+xml, application/xml")
            .send(),
    )
    .await
    .map_err(|_| "انتهت مدة طلب Easynews.".to_string())?
    .map_err(|error| format!("تعذّر الاتصال بـ Easynews: {error}"))?;
    let status = response.status();
    if status.as_u16() == 401 {
        return Err("بيانات Easynews غير صحيحة (HTTP 401).".into());
    }
    if status.as_u16() == 429 {
        let retry = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<u64>().ok())
            .unwrap_or(3);
        return Err(format!("RATE_LIMITED:{retry}"));
    }
    if !status.is_success() {
        return Err(format!("رفض Easynews الطلب (HTTP {}).", status.as_u16()));
    }
    let body = response.text().await.map_err(|error| error.to_string())?;
    Ok(parse_rss(&body, min_mb))
}

/// Parses Easynews' RSS 2.0 answer (`sS=5`) into NZB tokens for `dl-nzb`.
pub fn parse_rss(body: &str, min_mb: i64) -> Vec<Hit> {
    let mut reader = Reader::from_str(body);
    reader.config_mut().trim_text(false);
    let mut out = Vec::new();
    let mut title = String::new();
    let mut description = String::new();
    let mut enclosure_url = String::new();
    let mut size = 0i64;
    let mut tag = String::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(start)) => {
                tag = start.name().as_ref().to_string();
                if tag == "item" {
                    title.clear();
                    description.clear();
                    enclosure_url.clear();
                    size = 0;
                }
                if tag == "enclosure" {
                    for attribute in start.attributes().flatten() {
                        let name = unescape(attribute.key.as_ref());
                        let value = unescape(attribute.value.as_ref());
                        if name == "url" {
                            enclosure_url = value;
                        } else if name == "length" {
                            size = parse_size(&value);
                        }
                    }
                }
            }
            Ok(Event::Empty(empty)) => {
                if empty.name().as_ref() == "enclosure" {
                    for attribute in empty.attributes().flatten() {
                        let name = unescape(attribute.key.as_ref());
                        let value = unescape(attribute.value.as_ref());
                        if name == "url" {
                            enclosure_url = value;
                        } else if name == "length" {
                            size = parse_size(&value);
                        }
                    }
                }
            }
            Ok(Event::Text(text)) => match tag.as_str() {
                "title" => title.push_str(&text.xml10_content().into_owned()),
                "description" => description.push_str(&text.xml10_content().into_owned()),
                _ => {}
            },
            Ok(Event::CData(data)) if tag == "description" => {
                description.push_str(&data.as_ref().to_string());
            }
            Ok(Event::End(end)) if end.name().as_ref().to_string() == "item" => {
                if let Some(hit) = hit_of(&title, &description, &enclosure_url, size, min_mb) {
                    out.push(hit);
                }
                tag.clear();
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
    }
    out
}

fn unescape(value: &str) -> String {
    quick_xml::escape::unescape(value)
        .map(|value| value.into_owned())
        .unwrap_or_else(|_| value.to_string())
}

/// Easynews sends `length="4.2 GB"`, not a byte count.
fn parse_size(value: &str) -> i64 {
    if let Ok(bytes) = value.trim().parse::<i64>() {
        return bytes;
    }
    let Ok(re) = Regex::new(r"(?i)([\d.,]+)\s*([KMGT]?B|[KMGT])") else {
        return 0;
    };
    let Some(captures) = re.captures(value) else {
        return 0;
    };
    let Some(number) = captures.get(1).map(|value| {
        value
            .as_str()
            .replace(',', "")
            .parse::<f64>()
            .ok()
            .unwrap_or(0.0)
    }) else {
        return 0;
    };
    let unit = captures
        .get(2)
        .map(|value| value.as_str().to_ascii_uppercase())
        .unwrap_or_default();
    let multiplier = match unit.as_str() {
        "TB" | "T" => 1e12,
        "GB" | "G" => 1e9,
        "MB" | "M" => 1e6,
        "KB" | "K" => 1e3,
        _ => 1.0,
    };
    (number * multiplier) as i64
}

fn hit_of(title: &str, description: &str, enclosure: &str, size: i64, min_mb: i64) -> Option<Hit> {
    if title.trim().is_empty() || enclosure.is_empty() || size < min_mb.saturating_mul(1_000_000) {
        return None;
    }
    let url = reqwest::Url::parse(enclosure).ok()?;
    let segments: Vec<String> = url.path_segments()?.map(percent_decode).collect();
    let filename = segments.last()?.clone();
    let with_extension = segments.get(segments.len().saturating_sub(2))?.clone();
    let (hash_with_suffix, extension) = match with_extension.rfind('.') {
        Some(dot) => (
            with_extension[..dot].to_string(),
            with_extension[dot..].to_string(),
        ),
        None => (with_extension, String::new()),
    };
    let stem = if !extension.is_empty() && filename.ends_with(&extension) {
        filename[..filename.len() - extension.len()].to_string()
    } else {
        filename.clone()
    };
    let hash_re = Regex::new(r"archview\.html\?f=([0-9a-fA-F]{30,})").ok()?;
    let hash = hash_re
        .captures(description)
        .and_then(|captures| captures.get(1))
        .map(|value| value.as_str().to_string())
        .unwrap_or_else(|| {
            hash_with_suffix
                .chars()
                .take(hash_with_suffix.len().saturating_sub(4))
                .collect()
        });
    if hash.len() < 30 {
        return None;
    }
    let sig = url
        .query_pairs()
        .find(|(key, _)| key == "sig")
        .map(|(_, value)| value.into_owned())
        .unwrap_or_default();
    let b64 = |value: &str| {
        base64::engine::general_purpose::STANDARD
            .encode(value)
            .trim_end_matches('=')
            .to_string()
    };
    let mut id = format!("{hash}|{}:{}", b64(&stem), b64(&extension));
    if !sig.is_empty() {
        id.push_str("&sig=");
        id.push_str(&sig);
    }
    let timing = super::title_names::parse_release_timing(&filename);
    Some(Hit {
        id,
        title: title.trim().to_string(),
        filename,
        size_bytes: size,
        season: timing.season,
        episode: timing.episode,
        year: timing.year,
    })
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (hex(bytes[index + 1]), hex(bytes[index + 2])) {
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

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// A search hit as an ordinary stream card (the card title is the release name).
/// The release name as posters write it (the enclosure file name without its extension):
/// `El.Maddah.Ostouret.Al.Wadi.2022.S02E01.1080p.SHAHID.WEB-DL.AAC2.0.H.264-FIGHTER`.
/// The Usenet subject is the same name with its separators stripped, so it is kept only as
/// the card description (badge matching), never as the displayed name.
pub fn display_name(filename: &str, subject: &str) -> String {
    let name = filename.trim();
    let name = match name.rfind('.') {
        Some(dot) if name.len() - dot <= 5 => &name[..dot],
        _ => name,
    };
    if name.is_empty() {
        subject.trim().to_string()
    } else {
        name.to_string()
    }
}

pub fn stream_of(hit: &Hit) -> StreamItem {
    let display = display_name(&hit.filename, &hit.title);
    StreamItem {
        name: Some(display.clone()),
        title: Some(display),
        description: Some(hit.title.clone()),
        addon_name: ADDON_NAME.to_string(),
        addon_id: ADDON_ID.to_string(),
        stream_type: Some("easynews".to_string()),
        season: hit.season,
        episode: hit.episode,
        client_resolve: Some(serde_json::json!({
            "type": "easynews",
            "id": hit.id,
            "title": hit.title,
            "filename": hit.filename,
            "sizeBytes": hit.size_bytes,
            "season": hit.season,
            "episode": hit.episode,
            "year": hit.year,
        })),
        behavior_hints: StreamBehaviorHints {
            video_size: Some(hit.size_bytes),
            ..Default::default()
        },
        ..Default::default()
    }
}

pub fn hit_from_stream(stream: &StreamItem) -> Result<Hit, String> {
    let data = stream
        .client_resolve
        .as_ref()
        .filter(|value| value.get("type").and_then(serde_json::Value::as_str) == Some("easynews"))
        .ok_or("المصدر ليس مصدر Easynews.")?;
    let text = |key: &str| {
        data.get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
            .unwrap_or_default()
    };
    Ok(Hit {
        id: text("id"),
        title: text("title"),
        filename: text("filename"),
        size_bytes: data
            .get("sizeBytes")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0),
        season: data.get("season").and_then(serde_json::Value::as_i64),
        episode: data.get("episode").and_then(serde_json::Value::as_i64),
        year: data
            .get("year")
            .and_then(serde_json::Value::as_i64)
            .map(|year| year as i32),
    })
}

// ---------------------------------------------------------------- local NZB relay

struct Relay {
    port: u16,
    client: reqwest::Client,
    creds: Mutex<(String, String)>,
    ids: Mutex<HashMap<String, String>>,
}

static RELAY: OnceLock<Arc<Relay>> = OnceLock::new();

fn relay(settings: &Settings) -> Result<Arc<Relay>, String> {
    if let Some(relay) = RELAY.get() {
        return Ok(relay.clone());
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(|error| error.to_string())?;
    listener
        .set_nonblocking(true)
        .map_err(|error| error.to_string())?;
    let listener =
        tokio::net::TcpListener::from_std(listener).map_err(|error| error.to_string())?;
    let relay = Arc::new(Relay {
        port: listener
            .local_addr()
            .map_err(|error| error.to_string())?
            .port(),
        client: nuvio_core::net::http_client().map_err(|error| error.to_string())?,
        creds: Mutex::new((settings.username.clone(), settings.password.clone())),
        ids: Mutex::new(HashMap::new()),
    });
    let _ = RELAY.set(relay.clone());
    let running = relay.clone();
    crate::spawn(async move {
        loop {
            let Ok((socket, _)) = listener.accept().await else {
                continue;
            };
            let state = running.clone();
            crate::spawn(async move { serve(socket, state).await });
        }
    });
    Ok(relay)
}

async fn serve(mut socket: tokio::net::TcpStream, state: Arc<Relay>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut request = Vec::new();
    let mut byte = [0u8; 1];
    while request.len() < 16 * 1024 {
        match socket.read(&mut byte).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        request.push(byte[0]);
        if request.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let line = String::from_utf8_lossy(&request);
    let path = line.split_whitespace().nth(1).unwrap_or("");
    let token = path.strip_prefix("/nzb/").unwrap_or("");
    let id = state.ids.lock().expect("nzb tokens").get(token).cloned();
    let Some(id) = id else {
        let _ = socket
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await;
        return;
    };
    let (body_token, sig) = match id.split_once("&sig=") {
        Some((token, sig)) => (token, sig),
        None => (id.as_str(), ""),
    };
    let form_key = if sig.is_empty() {
        "0".to_string()
    } else {
        format!("0&sig={sig}")
    };
    let (username, password) = state.creds.lock().expect("easynews credentials").clone();
    let sent = state
        .client
        .post(NZB_URL)
        .basic_auth(&username, Some(&password))
        .form(&[("autoNZB", "1"), (form_key.as_str(), body_token)])
        .send()
        .await;
    let nzb = match sent {
        Ok(response) => response.bytes().await.ok(),
        Err(_) => None,
    }
    .filter(|bytes| bytes.windows(4).any(|window| window == b"<nzb"));
    let Some(nzb) = nzb else {
        let _ = socket
            .write_all(
                b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await;
        return;
    };
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/x-nzb\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        nzb.len()
    );
    let _ = socket.write_all(header.as_bytes()).await;
    let _ = socket.write_all(&nzb).await;
}

/// A localhost URL the Usenet engine can fetch the NZB from, plus a token used to find it later.
pub async fn open_stream(stream: &StreamItem, settings: &Settings) -> Result<String, String> {
    let hit = hit_from_stream(stream)?;
    let state = relay(settings)?;
    *state.creds.lock().expect("easynews credentials") =
        (settings.username.clone(), settings.password.clone());
    let seed = format!(
        "{}-{}",
        hit.id,
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );
    let token = nuvio_sync::crypto::sha256_hex(&seed);
    state
        .ids
        .lock()
        .expect("nzb tokens")
        .insert(token.clone(), hit.id);
    Ok(format!("http://127.0.0.1:{}/nzb/{token}", state.port))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> &'static str {
        r#"<?xml version="1.0"?><rss version="2.0"><channel><item>
          <title>Steps.2026.1080p.WEBRip.x264</title>
          <description><![CDATA[<a href="archview.html?f=d7a46713eaee18c746b3254b7d1492a50fd9d6ce&t=1760000000">view</a>]]></description>
          <enclosure url="https://members.easynews.com/dl/1/2/d7a46713eaee18c746b3254b7d1492a50fd9d6ceabcd.mkv/Steps.2026.1080p.WEBRip.x264.mkv?sig=abc123" length="2000000000" type="video/x-matroska"/>
        </item></channel></rss>"#
    }

    #[test]
    fn rss_item_becomes_an_nzb_token() {
        let hits = parse_rss(fixture(), 100);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].size_bytes, 2_000_000_000);
        assert!(
            hits[0]
                .id
                .starts_with("d7a46713eaee18c746b3254b7d1492a50fd9d6ce|")
        );
        assert!(hits[0].id.ends_with("&sig=abc123"));
        let stream = stream_of(&hits[0]);
        assert_eq!(
            crate::streams::kind_of(&stream),
            crate::streams::StreamKind::Easynews
        );
        assert_eq!(hit_from_stream(&stream).unwrap(), hits[0]);
    }

    #[test]
    fn easynews_rss_uses_escaped_urls_and_human_sizes() {
        let xml = r#"<?xml version="1.0"?><rss><channel><item>
          <title>Steps 2026</title>
          <enclosure url="https&#058;&#047;&#047;members.easynews.com&#047;dl&#047;auto&#047;443&#047;20fd0dfb7c49bc96e9eb1acb517c938f0dab971aaafe9.mkv&#047;Steps.2026.mkv?sig&#061;abc" length="4.2 GB"/>
        </item></channel></rss>"#;
        let hits = parse_rss(xml, 100);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].size_bytes, 4_200_000_000);
        assert!(hits[0].id.ends_with("&sig=abc"));
    }

    #[test]
    fn card_shows_the_clean_file_name_not_the_subject() {
        let hits = parse_rss(
            r#"<?xml version="1.0"?><rss><channel><item>
              <title>17 ElMaddahOstouretAlWadi2022S02E011080pSHAHIDWEB-DLAAC20H264-FIGHTERmkv 12433 16 GB</title>
              <enclosure url="https://members.easynews.com/dl/1/443/d7a46713eaee18c746b3254b7d1492a50fd9d6ce.mkv/El.Maddah.Ostouret.Al.Wadi.2022.S02E01.1080p.SHAHID.WEB-DL.AAC2.0.H.264-FIGHTER.mkv?sig=abc" length="1.6 GB"/>
            </item></channel></rss>"#,
            100,
        );
        assert_eq!(hits.len(), 1);
        assert_eq!((hits[0].season, hits[0].episode), (Some(2), Some(1)));
        let stream = stream_of(&hits[0]);
        assert_eq!(
            stream.title.as_deref(),
            Some("El.Maddah.Ostouret.Al.Wadi.2022.S02E01.1080p.SHAHID.WEB-DL.AAC2.0.H.264-FIGHTER")
        );
        assert_eq!((stream.season, stream.episode), (Some(2), Some(1)));
        assert_eq!(hit_from_stream(&stream).unwrap(), hits[0]);
    }

    #[test]
    fn too_small_releases_are_skipped() {
        assert!(parse_rss(fixture(), 3000).is_empty());
    }
}
