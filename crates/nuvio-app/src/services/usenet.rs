//! Usenet sources (ported from VyseTV's `lib/data/usenet`, GitLab main 99725e1): the user's own
//! NNTP providers and Newznab indexers, kept on this device only. Indexers are searched from Rust
//! (XML, no DOCTYPE, 4 MiB cap) and releases carry the NZB address the engine opens.
//!
//! This slice covers settings + search. Playback uses the separate Nuvio `nuvio-usenet` engine
//! (`NuvioMedia/nuvio-usenet-engine`, protocol 1) over its documented localhost JSON protocol

use nuvio_core::client::AddonClient;
use nuvio_core::stream::{StreamBehaviorHints, StreamItem};
use nuvio_store::nextgen::AppStore;
use nuvio_sync::crypto::sha256_hex;
use quick_xml::XmlVersion;
use quick_xml::events::Event;
use quick_xml::reader::Reader;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
#[cfg(unix)]
use std::fs;
use std::io::{BufRead, BufReader, Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Mutex, OnceLock};

const STORE_NAME: &str = "usenet-settings";
const MAX_XML: usize = 4 * 1024 * 1024;

/// One NNTP account. The effective address handed to the engine is
/// `nntps://user:pass@host:port/connections?priority=N` (VyseTV's `UsenetProvider.serverUrl`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub tls: bool,
    pub username: String,
    pub password: String,
    /// 1–4096 connections allowed by the account.
    pub connections: u32,
    pub enabled: bool,
    /// 1 (highest) … 5 (backup for articles the higher ones lack).
    pub priority: u8,
}

impl Default for Provider {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            host: String::new(),
            port: 563,
            tls: true,
            username: String::new(),
            password: String::new(),
            connections: 20,
            enabled: true,
            priority: 1,
        }
    }
}

impl Provider {
    pub fn problem(&self) -> Option<String> {
        if self.name.trim().is_empty() || self.host.trim().is_empty() {
            return Some("-name/host-".into());
        }
        if !(1..=65535).contains(&self.port)
            || !(1..=4096).contains(&self.connections)
            || !(1..=5).contains(&self.priority)
        {
            return Some("port 1–65535 · connections 1–4096 · priority 1–5".into());
        }
        if self.host.contains(['/', '@', '?', '#', ' ']) || self.username.contains(':') {
            return Some("host/username inválidos".into());
        }
        None
    }

    /// URL passed in `OpenRequest.servers`; credentials are URL-encoded here and never logged.
    pub fn server_url(&self) -> String {
        let scheme = if self.tls { "nntps" } else { "nntp" };
        let host = self
            .host
            .trim()
            .trim_start_matches('[')
            .trim_end_matches(']');
        let host = if host.contains(':') {
            format!("[{host}]")
        } else {
            host.to_string()
        };
        let auth = if self.username.is_empty() && self.password.is_empty() {
            String::new()
        } else {
            format!(
                "{}:{}@",
                encode_component(&self.username),
                encode_component(&self.password)
            )
        };
        format!(
            "{scheme}://{auth}{host}:{}/{}?priority={}",
            self.port, self.connections, self.priority
        )
    }
}

fn encode_component(value: &str) -> String {
    let mut out = String::new();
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

/// One Newznab indexer; `api_path` is appended to `api_url` (`/api` for a new one).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Indexer {
    pub id: String,
    pub name: String,
    pub api_url: String,
    pub api_path: String,
    pub api_key: String,
    pub enabled: bool,
    pub priority: u8,
    pub fetch_limit: Option<u32>,
}

impl Default for Indexer {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            api_url: String::new(),
            api_path: "/api".into(),
            api_key: String::new(),
            enabled: true,
            priority: 1,
            fetch_limit: None,
        }
    }
}

impl Indexer {
    pub fn endpoint(&self) -> String {
        let base = self.api_url.trim().trim_end_matches('/');
        let path = self.api_path.trim();
        if path.is_empty() {
            base.to_string()
        } else {
            format!("{base}/{}", path.trim_start_matches('/'))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    pub providers: Vec<Provider>,
    pub indexers: Vec<Indexer>,
    /// Ask lower-priority indexers only when the higher ones find nothing.
    pub fallback_priority: bool,
    pub max_results: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            providers: Vec::new(),
            indexers: Vec::new(),
            fallback_priority: false,
            max_results: 100,
        }
    }
}

fn all(store: &AppStore) -> BTreeMap<i64, Settings> {
    store.read(STORE_NAME).ok().flatten().unwrap_or_default()
}

pub fn settings(store: &AppStore, profile: i64) -> Settings {
    all(store).remove(&profile).unwrap_or_default()
}

pub fn set_settings(store: &AppStore, profile: i64, next: Settings) -> Result<(), String> {
    let mut map = all(store);
    map.insert(profile, next);
    store.write(STORE_NAME, &map).map_err(|e| e.to_string())
}

/// Newznab capabilities of an indexer (`t=caps`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Caps {
    pub movie_params: Vec<String>,
    pub tv_params: Vec<String>,
    pub search_available: bool,
    pub limit: u32,
}

fn param_list(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_ascii_lowercase)
        .collect()
}

fn attr<'a>(start: &'a quick_xml::events::BytesStart<'a>, name: &str) -> Option<String> {
    start
        .attributes()
        .flatten()
        .find(|item| item.key.as_ref() == name)
        .and_then(|item| {
            item.normalized_value(XmlVersion::Implicit1_0)
                .ok()
                .map(|value| value.into_owned())
        })
}

async fn fetch_xml(client: &AddonClient, url: &str) -> Result<Vec<u8>, String> {
    let bytes = client
        .get_bytes(url, MAX_XML)
        .await
        .map_err(|e| e.to_string())?;
    let lower = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]).to_ascii_lowercase();
    if lower.contains("<!doctype") || lower.contains("<!entity") {
        return Err("Newznab recusou um documento com DOCTYPE/entidades.".into());
    }
    Ok(bytes)
}

pub async fn caps(client: &AddonClient, indexer: &Indexer) -> Result<Caps, String> {
    let mut url = reqwest::Url::parse(&indexer.endpoint()).map_err(|e| e.to_string())?;
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("apikey", &indexer.api_key);
        query.append_pair("t", "caps");
    }
    let bytes = fetch_xml(client, url.as_str()).await?;
    let mut reader = Reader::from_reader(Cursor::new(bytes));
    let mut buf = Vec::new();
    let mut caps = Caps {
        search_available: true,
        limit: 100,
        ..Default::default()
    };
    loop {
        let event = reader.read_event_into(&mut buf);
        match event {
            Ok(Event::Start(start) | Event::Empty(start)) => match start.name().as_ref() {
                "movie-search" | "tv-search" => {
                    let available = attr(&start, "available").unwrap_or_else(|| "yes".into());
                    if available.eq_ignore_ascii_case("yes") {
                        let params =
                            param_list(&attr(&start, "supportedParams").unwrap_or_default());
                        if start.name().as_ref() == "movie-search" {
                            caps.movie_params = params;
                        } else {
                            caps.tv_params = params;
                        }
                    }
                }
                "search" => {
                    caps.search_available = attr(&start, "available")
                        .unwrap_or_else(|| "yes".into())
                        .eq_ignore_ascii_case("yes")
                }
                "limits" => {
                    caps.limit = attr(&start, "max")
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(100)
                        .clamp(1, 100)
                }
                _ => {}
            },
            Ok(Event::DocType(_)) => return Err("DOCTYPE não é aceite.".into()),
            Ok(Event::Eof) => break,
            Err(error) => return Err(format!("XML inválido: {error}")),
            _ => {}
        }
        buf.clear();
    }
    Ok(caps)
}

/// Usenet results are ordinary stream cards; playback turns them back into a release.
pub const ADDON_ID: &str = "builtin:usenet";
pub const ADDON_NAME: &str = "Usenet";

/// One release from a Newznab search.
#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub indexer_id: String,
    pub indexer_name: String,
    pub title: String,
    pub nzb_url: String,
    pub size_bytes: i64,
    pub published: String,
    pub imdb_id: Option<String>,
    pub tvdb_id: Option<i64>,
    pub season: Option<i64>,
    pub episode: Option<i64>,
    pub category: String,
}

/// A release as an ordinary stream card, so the Sources screen needs no Usenet-specific code.
pub fn stream_of(release: &Release) -> StreamItem {
    let parsed = crate::services::title_names::parse_release_timing(&release.title);
    let season = release.season.or(parsed.season);
    let episode = release.episode.or(parsed.episode);
    StreamItem {
        name: Some(release.title.clone()),
        title: Some(release.title.clone()),
        description: Some(format!("{} · {}", release.indexer_name, release.published)),
        addon_name: ADDON_NAME.to_string(),
        addon_id: ADDON_ID.to_string(),
        stream_type: Some("usenet".to_string()),
        season,
        episode,
        client_resolve: Some(serde_json::json!({
            "type": "usenet",
            "nzbUrl": release.nzb_url,
            "indexerId": release.indexer_id,
            "indexerName": release.indexer_name,
            "title": release.title,
            "sizeBytes": release.size_bytes,
            "published": release.published,
            "imdbId": release.imdb_id,
            "tvdbId": release.tvdb_id,
            "season": season,
            "episode": episode,
            "category": release.category,
        })),
        behavior_hints: StreamBehaviorHints {
            video_size: Some(release.size_bytes),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// The release behind a Usenet card, read back when the player opens it.
pub fn release_from_stream(stream: &StreamItem) -> Result<Release, String> {
    let data = stream
        .client_resolve
        .as_ref()
        .filter(|value| value.get("type").and_then(serde_json::Value::as_str) == Some("usenet"))
        .ok_or("المصدر ليس مصدر Usenet.")?;
    let text = |key: &str| {
        data.get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
            .unwrap_or_default()
    };
    let number = |key: &str| data.get(key).and_then(serde_json::Value::as_i64);
    Ok(Release {
        indexer_id: text("indexerId"),
        indexer_name: text("indexerName"),
        title: text("title"),
        nzb_url: text("nzbUrl"),
        size_bytes: number("sizeBytes").unwrap_or(0),
        published: text("published"),
        imdb_id: data
            .get("imdbId")
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        tvdb_id: number("tvdbId"),
        season: number("season"),
        episode: number("episode"),
        category: text("category"),
    })
}

#[derive(Default)]
struct Item {
    title: String,
    link: String,
    guid: String,
    enclosure: String,
    published: String,
    category: String,
    size: i64,
    imdb: Option<String>,
    tvdb: Option<i64>,
    season: Option<i64>,
    episode: Option<i64>,
}

impl Item {
    fn into_release(self, indexer: &Indexer) -> Option<Release> {
        let link = self
            .atlas_url(indexer)
            .unwrap_or_else(|| self.nzb_url().to_string());
        if self.title.trim().is_empty() || link.is_empty() {
            return None;
        }
        Some(Release {
            indexer_id: indexer.id.clone(),
            indexer_name: indexer.name.clone(),
            title: self.title,
            nzb_url: link,
            size_bytes: self.size,
            published: self.published,
            imdb_id: self.imdb,
            tvdb_id: self.tvdb,
            season: self.season,
            episode: self.episode,
            category: self.category,
        })
    }
}

impl Item {
    fn nzb_url(&self) -> &str {
        self.link.trim()
    }

    /// NZB Atlas links carry the user id (`i`) but not always the API key (`r`): rebuild the
    /// `getnzb/{guid}.nzb&i={id}&r={key}` form AtlasHub uses when the key is missing.
    fn atlas_url(&self, indexer: &Indexer) -> Option<String> {
        let host_of = |url: &str| {
            reqwest::Url::parse(url)
                .ok()
                .and_then(|parsed| parsed.host_str().map(str::to_string))
                .unwrap_or_default()
        };
        let source = [
            self.link.as_str(),
            self.guid.as_str(),
            self.enclosure.as_str(),
        ]
        .into_iter()
        .find(|candidate| host_of(candidate) == "nzbatlas.com" && candidate.contains("getnzb"))?;
        if source.contains("&r=") || source.contains("?r=") {
            return Some(source.trim().to_string());
        }
        let digits_in = |text: &str| -> Option<String> {
            let bytes = text.as_bytes();
            let mut index = 0;
            while index + 1 < bytes.len() {
                if bytes[index] == b'i'
                    && bytes[index + 1] == b'='
                    && (index == 0
                        || matches!(bytes[index - 1], b'?' | b'&')
                        || text[..index].ends_with(".nzb"))
                {
                    let start = index + 2;
                    let end = text[start..]
                        .char_indices()
                        .find(|(_, c)| !c.is_ascii_digit())
                        .map(|(at, _)| start + at)
                        .unwrap_or(text.len());
                    let digits = &text[start..end.min(start + 12)];
                    if !digits.is_empty() {
                        return Some(digits.to_string());
                    }
                }
                index += 1;
            }
            None
        };
        let user_id = digits_in(&self.link)
            .or_else(|| digits_in(&self.enclosure))
            .or_else(|| digits_in(&self.guid))?;
        let guid = [
            self.guid.as_str(),
            self.link.as_str(),
            self.enclosure.as_str(),
        ]
        .iter()
        .filter_map(|candidate| {
            let segment = candidate
                .trim()
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or("");
            let segment = segment.split(['&', '?']).next().unwrap_or("");
            let hex = segment.split(".nzb").next().unwrap_or(segment);
            (hex.len() == 32 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
                .then(|| hex.to_ascii_lowercase())
        })
        .next()?;
        Some(format!(
            "https://nzbatlas.com/getnzb/{guid}.nzb&i={user_id}&r={}",
            indexer.api_key
        ))
    }
}

/// Parses a Newznab RSS response; `DOCTYPE`/entities are refused before parsing.
pub fn parse_rss(bytes: &[u8], indexer: &Indexer) -> Result<Vec<Release>, String> {
    let lower = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]).to_ascii_lowercase();
    if lower.contains("<!doctype") || lower.contains("<!entity") {
        return Err("Newznab recusou um documento com DOCTYPE/entidades.".into());
    }
    let mut reader = Reader::from_reader(Cursor::new(bytes));
    let mut buf = Vec::new();
    let mut items = Vec::new();
    let mut current: Option<Item> = None;
    let mut tag = String::new();
    loop {
        let event = reader.read_event_into(&mut buf);
        match event {
            Ok(Event::Start(start)) => {
                let name = start.name().as_ref().to_string();
                if name == "item" {
                    current = Some(Item::default());
                }
                if name == "enclosure" {
                    if let (Some(item), Some(url)) = (current.as_mut(), attr(&start, "url")) {
                        item.enclosure = url;
                    }
                }
                tag = name;
            }
            Ok(Event::Empty(start)) => {
                if start.name().as_ref() == "enclosure" {
                    if let (Some(item), Some(url)) = (current.as_mut(), attr(&start, "url")) {
                        item.enclosure = url;
                    }
                }
                if start.name().as_ref().ends_with("attr") {
                    if let (Some(name), Some(value)) = (attr(&start, "name"), attr(&start, "value"))
                    {
                        if let Some(item) = current.as_mut() {
                            match name.to_ascii_lowercase().as_str() {
                                "size" => item.size = value.parse().unwrap_or(0),
                                "imdbid" => item.imdb = Some(value).filter(|v| !v.is_empty()),
                                "tvdbid" => item.tvdb = value.parse().ok(),
                                "season" => item.season = value.parse().ok(),
                                "episode" => item.episode = value.parse().ok(),
                                _ => {}
                            }
                        }
                    }
                }
            }
            Ok(Event::Text(text)) => {
                let value = text.xml10_content().into_owned();
                if let Some(item) = current.as_mut() {
                    match tag.as_str() {
                        "title" => item.title.push_str(&value),
                        "link" => item.link.push_str(&value),
                        "guid" => item.guid.push_str(&value),
                        "pubDate" => item.published.push_str(&value),
                        "category" => {
                            if item.category.is_empty() {
                                item.category = value;
                            }
                        }
                        _ => {}
                    }
                }
            }
            Ok(Event::End(end)) => {
                if end.name().as_ref() == "item" {
                    if let Some(item) = current.take() {
                        if let Some(release) = item.into_release(indexer) {
                            items.push(release);
                        }
                    }
                }
                tag.clear();
            }
            Ok(Event::DocType(_)) => return Err("DOCTYPE não é aceite.".into()),
            Ok(Event::Eof) => break,
            Err(error) => return Err(format!("XML inválido: {error}")),
            _ => {}
        }
        buf.clear();
    }
    Ok(items)
}

/// Searches every enabled indexer in priority order and concatenates their releases.
///
/// `queries` carries every spelling of the title worth asking for (the title itself, its
/// Franco/folded forms and its English name), each already suffixed by the caller (year for a
/// film, `SxxExx` for an episode). Each indexer is asked the structured Newznab search first
/// when its caps support it, then the free-text searches in order, stopping at the first one
/// that finds releases. A failed caps lookup still falls back to free text, and one failing
/// indexer never discards the others' releases.
pub async fn search(
    client: &AddonClient,
    config: &Settings,
    kind: &str,
    imdb_id: Option<&str>,
    tvdb_id: Option<i64>,
    season: Option<i64>,
    episode: Option<i64>,
    queries: &[String],
) -> Result<Vec<Release>, String> {
    let mut indexers: Vec<&Indexer> = config
        .indexers
        .iter()
        .filter(|indexer| indexer.enabled)
        .collect();
    indexers.sort_by_key(|indexer| indexer.priority);
    // Title relevance is checked against the un-suffixed spellings: a free-text hit for a
    // different work (`Baahubali` for `Raya and Sakina`) must not be shown just because the
    // indexer answered something.
    let bases: Vec<String> = {
        let mut bases: Vec<String> = Vec::new();
        for query in queries {
            let base = query_base(query);
            if !base.is_empty() && !bases.iter().any(|existing| existing == &base) {
                bases.push(base);
            }
        }
        bases
    };
    let mut out: Vec<Release> = Vec::new();
    let mut last_error: Option<String> = None;
    for indexer in indexers {
        let capabilities = caps(client, indexer).await.unwrap_or_default();
        let limit = indexer
            .fetch_limit
            .or(Some(capabilities.limit.max(1)))
            .unwrap_or(100)
            .min(100);
        let mut attempts: Vec<String> = Vec::new();
        if let Some(url) = structured_url(
            indexer,
            &capabilities,
            kind,
            imdb_id,
            tvdb_id,
            season,
            episode,
            limit,
        ) {
            attempts.push(url);
        }
        for query in queries {
            if let Ok(mut url) = reqwest::Url::parse(&indexer.endpoint()) {
                {
                    let mut pairs = url.query_pairs_mut();
                    pairs.append_pair("apikey", &indexer.api_key);
                    pairs.append_pair("limit", &limit.to_string());
                    pairs.append_pair("t", "search");
                    if !query.trim().is_empty() {
                        pairs.append_pair("q", query);
                    }
                }
                attempts.push(url.to_string());
            }
        }
        let mut found: Vec<Release> = Vec::new();
        for url in attempts {
            match fetch_xml(client, &url)
                .await
                .and_then(|bytes| parse_rss(&bytes, indexer))
            {
                Ok(mut releases) => {
                    // A free-text hit for another season/episode must not stop the search:
                    // the next spelling may name this exact episode.
                    releases.retain(|release| {
                        let parsed =
                            crate::services::title_names::parse_release_timing(&release.title);
                        crate::services::title_names::timing_matches(
                            &crate::services::title_names::ReleaseTiming {
                                season: release.season.or(parsed.season),
                                episode: release.episode.or(parsed.episode),
                                year: parsed.year,
                            },
                            season,
                            episode,
                            None,
                        ) && (bases.is_empty()
                            || crate::services::title_names::title_matches(&bases, &release.title))
                    });
                    if !releases.is_empty() {
                        found.append(&mut releases);
                        break;
                    }
                }
                Err(error) => last_error = Some(error),
            }
        }
        for release in found.into_iter().take(config.max_results.max(1)) {
            if !out
                .iter()
                .any(|existing| existing.nzb_url == release.nzb_url)
            {
                out.push(release);
            }
        }
        if config.fallback_priority && !out.is_empty() {
            break;
        }
    }
    if out.is_empty() {
        if let Some(error) = last_error {
            return Err(error);
        }
    }
    Ok(out)
}

/// The title part of a suffixed free-text query (`Title 1982` or `Title S01E01` → `Title`).
fn query_base(query: &str) -> String {
    let mut base = query.trim().to_string();
    let bytes = base.as_bytes();
    // Suffixes are ASCII, so test the trailing bytes before touching the string: slicing by
    // `len() - 7`/`len() - 5` lands inside a multibyte character for Arabic titles ending the
    // query (e.g. "الأعراف"), which used to panic the whole stream search worker.
    let mut cut = None;
    // Episode suffix: " S01E01" (7 bytes) at the very end.
    if bytes.len() > 7 {
        let tail = &bytes[bytes.len() - 7..];
        let is_suffix = tail[0] == b' '
            && matches!(tail[1], b'S' | b's')
            && tail[2..]
                .iter()
                .all(|b| b.is_ascii_digit() || matches!(b, b'E' | b'e'))
            && tail.iter().filter(|b| matches!(b, b'E' | b'e')).count() == 1;
        if is_suffix {
            cut = Some(bytes.len() - 7);
        }
    }
    // Year suffix: " 1982" (5 bytes) at the very end.
    if cut.is_none() && bytes.len() > 5 {
        let tail = &bytes[bytes.len() - 5..];
        if tail[0] == b' ' && tail[1..].iter().all(u8::is_ascii_digit) {
            cut = Some(bytes.len() - 5);
        }
    }
    if let Some(cut) = cut {
        base.truncate(cut);
    }
    base.trim().to_string()
}

/// The structured `t=movie`/`t=tvsearch` URL, when the indexer's caps support an id (or the
/// season/episode) we actually have. `None` asks the caller to use free-text search instead.
#[allow(clippy::too_many_arguments)]
fn structured_url(
    indexer: &Indexer,
    capabilities: &Caps,
    kind: &str,
    imdb_id: Option<&str>,
    tvdb_id: Option<i64>,
    season: Option<i64>,
    episode: Option<i64>,
    limit: u32,
) -> Option<String> {
    let params = if kind == "tv" {
        &capabilities.tv_params
    } else {
        &capabilities.movie_params
    };
    let has = |name: &str| params.iter().any(|param| param == name);
    let use_imdb = imdb_id.filter(|_| has("imdbid"));
    let use_tvdb = tvdb_id.filter(|_| has("tvdbid"));
    // Season/episode alone do not identify a title: without an id the structured search would
    // return some other show's episode, so it is only built when an id is actually sent.
    if use_imdb.is_none() && use_tvdb.is_none() {
        return None;
    }
    let use_season = season.filter(|_| has("season"));
    let use_episode = episode.filter(|_| has("ep"));
    let mut url = reqwest::Url::parse(&indexer.endpoint()).ok()?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("apikey", &indexer.api_key);
        pairs.append_pair("limit", &limit.to_string());
        pairs.append_pair("t", if kind == "tv" { "tvsearch" } else { "movie" });
        if let Some(id) = use_imdb {
            pairs.append_pair("imdbid", id);
        }
        if let Some(id) = use_tvdb {
            pairs.append_pair("tvdbid", &id.to_string());
        }
        if let Some(value) = use_season {
            pairs.append_pair("season", &value.to_string());
        }
        if let Some(value) = use_episode {
            pairs.append_pair("ep", &value.to_string());
        }
    }
    Some(url.to_string())
}

// ---------------------------------------------------------------- engine (nuvio-usenet)

/// The engine is an external Go program shipped by NuvioMedia (`NuvioMedia/nuvio-usenet-engine`,
/// GPL-3.0, see its `NOTICE.md` and `licenses/`). Set `NUVIO_USENET_ENGINE` to its absolute path;
/// otherwise `nuvio-usenet` is looked up in PATH. Where the engine can be, in order: explicit
/// override, the app bundle (beside the executable or in `lib/`), the path baked in at build time,
/// then PATH. It is always a separate program — nothing from the Go engine is linked into this app.
#[cfg(windows)]
fn engine_name() -> &'static str {
    "nuvio-usenet.exe"
}

#[cfg(not(windows))]
fn engine_name() -> &'static str {
    "nuvio-usenet"
}

fn engine_candidates() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(path) = std::env::var("NUVIO_USENET_ENGINE")
        .ok()
        .filter(|value| !value.trim().is_empty())
    {
        paths.push(PathBuf::from(path));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            paths.push(dir.join(engine_name()));
            paths.push(dir.join("lib").join(engine_name()));
            paths.push(dir.join("..").join("lib").join(engine_name()));
            #[cfg(target_os = "macos")]
            {
                // Inside `NuvioAstra.app/Contents/MacOS/`: Resources layouts used by macOS bundles.
                paths.push(dir.join("..").join("Resources").join(engine_name()));
                paths.push(dir.join("..").join("Resources").join("bin").join(engine_name()));
                paths.push(dir.join("..").join("Resources").join("lib").join(engine_name()));
                paths.push(
                    dir.join("..")
                        .join("Resources")
                        .join("native")
                        .join("macos")
                        .join(engine_name()),
                );
            }
        }
    }
    if let Some(bundled) = option_env!("NUVIO_USENET_BUNDLED") {
        paths.push(PathBuf::from(bundled));
    }
    paths
}

#[cfg(unix)]
fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn executable(_path: &Path) -> bool {
    true
}

/// The path we actually start. A bundled file that cannot be run (read-only AppImage) is copied
/// into the app's own data folder and marked executable, like VyseTV does on Linux.
fn runnable_engine() -> Result<PathBuf, String> {
    let found = engine_candidates()
        .into_iter()
        .find(|path| path.is_file())
        .or_else(|| {
            std::env::var_os("PATH").and_then(|paths| {
                std::env::split_paths(&paths)
                    .map(|dir| dir.join(engine_name()))
                    .find(|path| path.is_file())
            })
        })
        .ok_or_else(|| {
            "محرّك Usenet غير موجود. ثبّت nuvio-usenet أو اضبط NUVIO_USENET_ENGINE على مساره."
                .to_string()
        })?;
    if executable(&found) {
        return Ok(found);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir = nuvio_store::nextgen::default_app_dir()
            .map_err(|error| error.to_string())?
            .join("usenet");
        let copy = dir.join(engine_name());
        let same_size = fs::metadata(&copy)
            .ok()
            .zip(fs::metadata(&found).ok())
            .is_some_and(|(a, b)| a.len() == b.len());
        if !copy.is_file() || !same_size {
            fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
            fs::copy(&found, &copy).map_err(|error| error.to_string())?;
        }
        let mut permissions = fs::metadata(&copy)
            .map_err(|error| error.to_string())?
            .permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&copy, permissions).map_err(|error| error.to_string())?;
        return Ok(copy);
    }
    #[cfg(not(unix))]
    Ok(found)
}

pub fn engine_path() -> String {
    runnable_engine()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "nuvio-usenet".into())
}

pub fn engine_available() -> bool {
    runnable_engine().is_ok()
}

struct EngineState {
    child: Child,
    stdin: ChildStdin,
    http: reqwest::Client,
    port: u16,
    token: String,
    nonce: u64,
    /// The one session this app owns. The engine refuses new sessions once two exist
    /// (HTTP 409), so every open replaces the previous one instead of accumulating them.
    session_id: Option<String>,
}

static ENGINE: OnceLock<Mutex<Option<EngineState>>> = OnceLock::new();

fn engine() -> &'static Mutex<Option<EngineState>> {
    ENGINE.get_or_init(|| Mutex::new(None))
}

fn new_token() -> String {
    let seed = format!(
        "{}-{}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
        std::process::id(),
        std::thread::current().name().unwrap_or("usenet")
    );
    let mut token = sha256_hex(&seed);
    token.push_str(&sha256_hex(&token));
    token
}

/// Starts the engine if needed. It reads one bootstrap answer from stdout and lives until the app
/// stops it (or its stdin closes). Call from a worker thread: the first line read blocks briefly.
pub fn start_engine() -> Result<(), String> {
    let mut slot = engine().lock().map_err(|e| e.to_string())?;
    if slot.is_some() {
        return Ok(());
    }
    if !engine_available() {
        return Err(format!(
            "محرّك Usenet غير موجود. ثبّت nuvio-usenet أو اضبط NUVIO_USENET_ENGINE على مساره."
        ));
    }
    let token = new_token();
    let path = runnable_engine()?;
    let mut child = Command::new(&path)
        .env("GODEBUG", "madvdontneed=1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("تعذّر تشغيل محرّك Usenet: {e}"))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or("لا يمكن الكتابة إلى محرّك Usenet.")?;
    let bootstrap = serde_json::json!({
        "token": token,
        "certificates": [],
        "memoryMiB": 256,
        "nzbCacheDir": std::env::temp_dir().join("nuvio-usenet-nzb").to_string_lossy(),
    });
    writeln!(stdin, "{bootstrap}").map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(child.stdout.take().ok_or("المحرّك لم يفتح stdout.")?);
    let mut line = String::new();
    reader.read_line(&mut line).map_err(|e| e.to_string())?;
    let answer: serde_json::Value =
        serde_json::from_str(line.trim()).map_err(|e| format!("ردّ المحرّك غير صالح: {e}"))?;
    let protocol = answer
        .get("protocol")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    if protocol != 1 {
        let _ = child.kill();
        return Err(format!("بروتوكول المحرّك غير متوافق ({protocol})."));
    }
    let port = answer
        .get("port")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    if !(1..=65535).contains(&port) {
        let _ = child.kill();
        return Err("المحرّك لم يبلّغ عن منفذ صالح.".into());
    }
    *slot = Some(EngineState {
        child,
        stdin,
        http: reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(120))
            .build()
            .map_err(|e| e.to_string())?,
        port: port as u16,
        token,
        nonce: 0,
        session_id: None,
    });
    Ok(())
}

#[derive(Debug, Clone, Deserialize)]
struct OpenedSession {
    id: String,
    path: String,
    #[serde(default)]
    filename: String,
}

/// Opens an NZB release in the engine and returns the localhost stream URL for the player.
pub async fn open_release(release: &Release, config: &Settings) -> Result<String, String> {
    open_release_inner(release, config, false).await
}

/// Like [`open_release`], for an NZB served by a local relay (Easynews). The engine refuses
/// `127.0.0.1` NZB addresses unless private addresses are explicitly allowed for this session.
pub async fn open_release_private(release: &Release, config: &Settings) -> Result<String, String> {
    open_release_inner(release, config, true).await
}

async fn open_release_inner(
    release: &Release,
    config: &Settings,
    allow_private: bool,
) -> Result<String, String> {
    start_engine()?;
    let mut slot = engine().lock().map_err(|e| e.to_string())?;
    let state = slot.as_mut().ok_or("المحرّك غير مشغّل.")?;
    state.nonce += 1;
    let servers: Vec<String> = config
        .providers
        .iter()
        .filter(|provider| provider.enabled)
        .filter(|provider| provider.problem().is_none())
        .map(Provider::server_url)
        .collect();
    if servers.is_empty() {
        return Err("لا مزوّد NNTP مفعّل وصالح. أضف مزوّداً في الإعدادات.".into());
    }
    let body = serde_json::json!({
        "cacheScope": "unscoped",
        "nzbUrl": release.nzb_url,
        "servers": servers,
        "headers": {},
        "season": release.season.unwrap_or(0),
        "episode": release.episode.unwrap_or(0),
        "config": {
            "profile": "balanced",
            "readAhead": 0,
            "maxConnections": 0,
            "fastMkvStartup": true,
            "fastNzbFetch": true,
            "cacheNzb": true,
            "allowPrivateNetwork": allow_private,
            "holeFilling": true,
            "maxMissingArticles": 10,
            "maxConsecutiveMissing": 5
        }
    });
    let url = format!("http://127.0.0.1:{}/sessions", state.port);
    // Replace our previous session: the engine allows at most two and answers 409 beyond that.
    if let Some(previous) = state.session_id.take() {
        let _ = state
            .http
            .delete(format!("http://127.0.0.1:{}/sessions/{previous}", state.port))
            .bearer_auth(&state.token)
            .send()
            .await;
    }
    let mut attempt = 0;
    loop {
        attempt += 1;
        let response = state
            .http
            .post(&url)
            .bearer_auth(&state.token)
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("تعذّر فتح NZB في المحرّك: {e}"))?;
        let status = response.status().as_u16();
        if status == 409 && attempt == 1 {
            // Another of our sessions is still winding down: give it a moment and retry once.
            tokio::time::sleep(std::time::Duration::from_millis(600)).await;
            continue;
        }
        if !response.status().is_success() {
            let kind = response
                .headers()
                .get("X-Usenet-Failure")
                .and_then(|value| value.to_str().ok())
                .unwrap_or("")
                .to_string();
            let body = response.text().await.unwrap_or_default();
            let body = body.trim().chars().take(240).collect::<String>();
            return Err(if kind.is_empty() {
                format!("المحرّك رفض الجلسة ({status}): {body}")
            } else {
                format!("المحرّك رفض الجلسة ({status}, {kind}): {body}")
            });
        }
        let opened: OpenedSession = response.json().await.map_err(|e| e.to_string())?;
        state.session_id = Some(opened.id.clone());
        return Ok(format!("http://127.0.0.1:{}{}", state.port, opened.path));
    }
}

pub fn stop_engine() {
    if let Ok(mut slot) = engine().lock() {
        if let Some(mut state) = slot.take() {
            let _ = state.stdin.flush();
            drop(state.stdin);
            let _ = state.child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn indexer() -> Indexer {
        Indexer {
            id: "i1".into(),
            name: "Test".into(),
            api_url: "https://indexer.test".into(),
            api_path: "/api".into(),
            api_key: "secret".into(),
            enabled: true,
            priority: 1,
            fetch_limit: None,
        }
    }

    #[test]
    fn provider_url_encodes_credentials_and_priority() {
        let provider = Provider {
            name: "News".into(),
            host: "news.example.com".into(),
            username: "user".into(),
            password: "p@ss".into(),
            connections: 20,
            priority: 2,
            ..Default::default()
        };
        assert_eq!(provider.problem(), None);
        assert_eq!(
            provider.server_url(),
            "nntps://user:p%40ss@news.example.com:563/20?priority=2"
        );
    }

    #[test]
    fn indexer_endpoint_appends_api_path() {
        let mut indexer = indexer();
        indexer.api_url = "https://indexer.test/".into();
        assert_eq!(indexer.endpoint(), "https://indexer.test/api");
        indexer.api_path.clear();
        assert_eq!(indexer.endpoint(), "https://indexer.test");
    }

    #[test]
    fn query_base_handles_arabic_suffixes() {
        assert_eq!(query_base("الأعراف"), "الأعراف");
        assert_eq!(query_base("الأعراف S01E01"), "الأعراف");
        assert_eq!(query_base("الأعراف 2024"), "الأعراف");
        assert_eq!(query_base("Arafa S01E01"), "Arafa");
        assert_eq!(query_base("Arafa 2024"), "Arafa");
        assert_eq!(query_base("اللعبة"), "اللعبة");
    }

    #[test]
    fn a_release_round_trips_through_a_stream_card() {
        let release = Release {
            indexer_id: "idx".into(),
            indexer_name: "NZB Finder".into(),
            title: "Steps.2026.1080p.WEBRip".into(),
            nzb_url: "https://indexer.test/getnzb/1".into(),
            size_bytes: 2_000_000_000,
            published: "Mon, 01 Jan 2026".into(),
            imdb_id: Some("tt1234567".into()),
            tvdb_id: Some(42),
            season: Some(1),
            episode: Some(3),
            category: "Movies".into(),
        };
        let stream = stream_of(&release);
        assert_eq!(
            crate::streams::kind_of(&stream),
            crate::streams::StreamKind::Usenet
        );
        assert_eq!(release_from_stream(&stream).unwrap(), release);
    }

    #[test]
    fn nzbatlas_link_gains_the_api_key_when_missing() {
        let indexer = Indexer {
            api_key: "KEY123".into(),
            ..indexer()
        };
        let xml = br#"<?xml version="1.0"?><rss><channel><item>
            <title>Al.Maddah.S01E01.1080p</title>
            <link>https://nzbatlas.com/getnzb/0123456789abcdef0123456789abcdef.nzb&amp;i=42</link>
            <guid>https://nzbatlas.com/details/0123456789abcdef0123456789abcdef</guid>
            <pubDate>Mon, 01 Jan 2026 00:00:00 +0000</pubDate>
        </item></channel></rss>"#;
        let releases = parse_rss(xml, &indexer).unwrap();
        assert_eq!(releases.len(), 1);
        assert_eq!(
            releases[0].nzb_url,
            "https://nzbatlas.com/getnzb/0123456789abcdef0123456789abcdef.nzb&i=42&r=KEY123"
        );
    }

    #[test]
    fn structured_search_only_when_caps_support_an_id_we_have() {
        // No caps (failed lookup): no structured attempt, so free text is used instead.
        assert!(
            structured_url(
                &indexer(),
                &Caps::default(),
                "movie",
                Some("tt1"),
                None,
                None,
                None,
                100
            )
            .is_none()
        );
        let caps = Caps {
            movie_params: vec!["imdbid".into()],
            ..Default::default()
        };
        let url = structured_url(
            &indexer(),
            &caps,
            "movie",
            Some("tt1"),
            None,
            None,
            None,
            100,
        )
        .unwrap();
        assert!(url.contains("t=movie"), "{url}");
        assert!(url.contains("imdbid=tt1"), "{url}");
        // Caps support it, but we have no id to send.
        assert!(structured_url(&indexer(), &caps, "movie", None, None, None, None, 100).is_none());
        // Season/episode alone (no id) must not build a structured search either.
        let tv_caps = Caps {
            tv_params: vec!["season".into(), "ep".into()],
            ..Default::default()
        };
        assert!(
            structured_url(
                &indexer(),
                &tv_caps,
                "tv",
                None,
                None,
                Some(1),
                Some(1),
                100
            )
            .is_none()
        );
    }

    #[test]
    fn rss_releases_keep_attributes_and_refuse_doctype() {
        let xml = br#"<?xml version="1.0"?><rss><channel><item>
            <title>Example.2026.1080p</title><link>https://indexer.test/nzb/1</link>
            <pubDate>Mon, 01 Jan 2026 00:00:00 +0000</pubDate><category>Movies</category>
            <newznab:attr name="size" value="123456789"/>
            <newznab:attr name="imdbid" value="tt1234567"/>
        </item></channel></rss>"#;
        let releases = parse_rss(xml, &indexer()).unwrap();
        assert_eq!(releases.len(), 1);
        assert_eq!(releases[0].nzb_url, "https://indexer.test/nzb/1");
        assert_eq!(releases[0].size_bytes, 123_456_789);
        assert_eq!(releases[0].imdb_id.as_deref(), Some("tt1234567"));
        let bad = b"<!DOCTYPE rss [<!ENTITY x SYSTEM 'file:///etc/passwd'>]><rss/>";
        assert!(parse_rss(bad, &indexer()).is_err());
    }
}
