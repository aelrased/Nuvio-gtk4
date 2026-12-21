//! Xtream Codes portal support for Live TV (live, movies and series), like VyseTV's portal browser.
//!
//! The portal credentials live in the app data directory (`gtk-portals`); requests go through the
//! existing addon HTTP client. Portals are read-only for the UI once added.

use nuvio_app::services::livetv::Channel;
use nuvio_app::services::title_names;
use nuvio_app::AppCore;
use nuvio_core::client::AddonClient;
use nuvio_core::stream::{StreamBehaviorHints, StreamItem};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone, Serialize, Deserialize)]
pub struct Portal {
    pub name: String,
    pub server: String,
    pub username: String,
    pub password: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Live,
    Movies,
    Series,
}

#[derive(Clone)]
pub struct Category {
    pub id: String,
    pub name: String,
}

#[derive(Clone)]
pub struct VodItem {
    pub id: String,
    pub name: String,
    pub image: Option<String>,
    pub category_id: String,
    /// Direct stream URL for a movie; empty for a series (its episodes are fetched on open).
    pub url: String,
    pub series_id: Option<String>,
}

#[derive(Clone)]
pub struct Episode {
    pub id: String,
    pub title: String,
    pub season: i64,
    pub episode: i64,
    pub url: String,
}

pub fn load_portals(core: &AppCore) -> Vec<Portal> {
    core.app_store
        .read("gtk-portals")
        .ok()
        .flatten()
        .unwrap_or_default()
}

pub fn save_portals(core: &AppCore, portals: &[Portal]) {
    let _ = core.app_store.write("gtk-portals", &portals.to_vec());
}

/// Derives the portal from an Xtream stream URL (`/live/user/pass/id`, `/movie/...` or
/// `/series/...`), so an imported M3U unlocks the portal's movie and series libraries too.
pub fn infer_from_url(url: &str) -> Option<Portal> {
    let (scheme, rest) = url.split_once("://")?;
    let mut parts = rest.split('/');
    let host = parts.next()?;
    let kind = parts.next()?;
    if !matches!(kind, "live" | "movie" | "series") {
        return None;
    }
    let username = parts.next()?.to_string();
    let password = parts.next()?.to_string();
    if username.is_empty() || password.is_empty() {
        return None;
    }
    Some(Portal {
        name: host.to_string(),
        server: format!("{scheme}://{host}"),
        username,
        password,
    })
}

fn server(portal: &Portal) -> String {
    portal.server.trim().trim_end_matches('/').to_string()
}

fn enc(value: &str) -> String {
    let mut out = String::new();
    for byte in value.as_bytes() {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

fn api_root(portal: &Portal) -> String {
    format!(
        "{}/player_api.php?username={}&password={}",
        server(portal),
        enc(&portal.username),
        enc(&portal.password)
    )
}

fn api(portal: &Portal, action: &str) -> String {
    format!("{}&action={}", api_root(portal), action)
}

/// Subscription expiry from the portal's login response, as `07 Feb 2027`.
pub async fn fetch_expiry(client: &AddonClient, portal: &Portal) -> Option<String> {
    let raw = client.get_text(&api_root(portal), true).await.ok()?;
    let value: Value = serde_json::from_str(&raw).ok()?;
    let stamp = text(value.get("user_info")?, "exp_date").parse::<i64>().ok()?;
    (stamp > 0).then(|| format_day(stamp))
}

fn format_day(timestamp: i64) -> String {
    // Howard Hinnant's civil_from_days, in UTC; the portal only sends a unix timestamp.
    let days = timestamp.div_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!("{day:02} {} {year}", MONTHS[(month - 1) as usize])
}

fn text(value: &Value, key: &str) -> String {
    match value.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    }
}

fn categories(value: &Value) -> Vec<Category> {
    value
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    let id = text(row, "category_id");
                    let name = text(row, "category_name");
                    (!id.is_empty() && !name.is_empty()).then_some(Category { id, name })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Checks the login and returns the live categories and channels of one portal.
pub async fn fetch_live(
    client: &AddonClient,
    portal: &Portal,
) -> Result<(Vec<Category>, Vec<Channel>), String> {
    let raw = client
        .get_text(&api(portal, "get_live_categories"), true)
        .await
        .map_err(|error| error.to_string())?;
    let value: Value = serde_json::from_str(&raw).map_err(|error| error.to_string())?;
    let cats = categories(&value);
    let names: std::collections::HashMap<String, String> = cats
        .iter()
        .map(|cat| (cat.id.clone(), cat.name.clone()))
        .collect();
    let raw = client
        .get_text(&api(portal, "get_live_streams"), true)
        .await
        .map_err(|error| error.to_string())?;
    let value: Value = serde_json::from_str(&raw).map_err(|error| error.to_string())?;
    let mut channels = Vec::new();
    for row in value.as_array().map(Vec::as_slice).unwrap_or_default() {
        let id = text(row, "stream_id");
        let name = text(row, "name");
        if id.is_empty() || name.is_empty() {
            continue;
        }
        let category_id = text(row, "category_id");
        let genre = names.get(&category_id).cloned().unwrap_or_default();
        let icon = text(row, "stream_icon");
        let url = format!(
            "{}/live/{}/{}/{}.m3u8",
            server(portal),
            enc(&portal.username),
            enc(&portal.password),
            enc(&id)
        );
        channels.push(Channel {
            key: format!("xtream:{}:{}:{}", portal.server, portal.username, id),
            meta_id: url.clone(),
            content_type: "tv".into(),
            name,
            logo: (!icon.is_empty()).then_some(icon),
            genres: if genre.is_empty() { Vec::new() } else { vec![genre] },
            addon_name: portal.name.clone(),
            url: Some(url),
        });
    }
    Ok((cats, channels))
}

pub async fn fetch_categories(
    client: &AddonClient,
    portal: &Portal,
    section: Section,
) -> Result<Vec<Category>, String> {
    let action = match section {
        Section::Live => "get_live_categories",
        Section::Movies => "get_vod_categories",
        Section::Series => "get_series_categories",
    };
    let raw = client
        .get_text(&api(portal, action), true)
        .await
        .map_err(|error| error.to_string())?;
    let value: Value = serde_json::from_str(&raw).map_err(|error| error.to_string())?;
    Ok(categories(&value))
}

/// Movies or series of one category.
pub async fn fetch_items(
    client: &AddonClient,
    portal: &Portal,
    section: Section,
    category_id: &str,
) -> Result<Vec<VodItem>, String> {
    let action = match section {
        Section::Movies => "get_vod_streams",
        Section::Series => "get_series",
        Section::Live => return Ok(Vec::new()),
    };
    let mut url = format!(
        "{}&category_id={}",
        api(portal, action),
        enc(category_id)
    );
    if category_id.is_empty() {
        url = api(portal, action);
    }
    let raw = client
        .get_text(&url, true)
        .await
        .map_err(|error| error.to_string())?;
    let value: Value = serde_json::from_str(&raw).map_err(|error| error.to_string())?;
    let mut items = Vec::new();
    for row in value.as_array().map(Vec::as_slice).unwrap_or_default() {
        let (id, name, image) = match section {
            Section::Movies => (
                text(row, "stream_id"),
                text(row, "name"),
                text(row, "stream_icon"),
            ),
            _ => (
                text(row, "series_id"),
                text(row, "name"),
                text(row, "cover"),
            ),
        };
        if id.is_empty() || name.is_empty() {
            continue;
        }
        let (url, series_id) = match section {
            Section::Movies => {
                let ext = {
                    let raw = text(row, "container_extension");
                    if raw.is_empty() { "mp4".to_string() } else { raw }
                };
                (
                    format!(
                        "{}/movie/{}/{}/{}.{}",
                        server(portal),
                        enc(&portal.username),
                        enc(&portal.password),
                        enc(&id),
                        ext
                    ),
                    None,
                )
            }
            _ => (String::new(), Some(id.clone())),
        };
        items.push(VodItem {
            id,
            name,
            image: (!image.is_empty()).then_some(image),
            category_id: text(row, "category_id"),
            url,
            series_id,
        });
    }
    Ok(items)
}

/// Episodes of a series (`get_series_info`), flattened and sorted by season/episode.
pub async fn fetch_episodes(
    client: &AddonClient,
    portal: &Portal,
    series_id: &str,
) -> Result<Vec<Episode>, String> {
    let url = format!(
        "{}&series_id={}",
        api(portal, "get_series_info"),
        enc(series_id)
    );
    let raw = client
        .get_text(&url, true)
        .await
        .map_err(|error| error.to_string())?;
    let value: Value = serde_json::from_str(&raw).map_err(|error| error.to_string())?;
    let mut out = Vec::new();
    let mut seen_per_season: HashMap<i64, i64> = HashMap::new();
    if let Some(seasons) = value.get("episodes").and_then(Value::as_object) {
        for rows in seasons.values() {
            for row in rows.as_array().map(Vec::as_slice).unwrap_or_default() {
                let id = text(row, "id");
                if id.is_empty() {
                    continue;
                }
                let ext = {
                    let raw = text(row, "container_extension");
                    if raw.is_empty() { "mp4".to_string() } else { raw }
                };
                let raw_title = text(row, "title");
                // Many portals omit `season`/`episode` and put `S01E02` only in the title.
                let timing = title_names::parse_release_timing(&raw_title);
                let row_season = text(row, "season").parse::<i64>().ok();
                let row_episode = text(row, "episode").parse::<i64>().ok();
                let season = row_season
                    .filter(|value| *value > 0)
                    .or(timing.season)
                    .or(row_season)
                    .unwrap_or(0);
                let mut episode = row_episode
                    .filter(|value| *value > 0)
                    .or(timing.episode)
                    .unwrap_or(0);
                if episode <= 0 {
                    // Last resort for portals with neither the field nor `SxxEyy`: number the
                    // rows in their listed order within each season.
                    let next = seen_per_season.entry(season).or_insert(0);
                    *next += 1;
                    episode = *next;
                } else {
                    let last = seen_per_season.entry(season).or_insert(0);
                    *last = (*last).max(episode);
                }
                let title = if raw_title.is_empty() {
                    crate::gtk_ui::i18n::t_fmt("الحلقة {}", &[format!("{}", id)])
                } else {
                    raw_title
                };
                out.push(Episode {
                    id: id.clone(),
                    title,
                    season,
                    episode,
                    url: format!(
                        "{}/series/{}/{}/{}.{}",
                        server(portal),
                        enc(&portal.username),
                        enc(&portal.password),
                        enc(&id),
                        ext
                    ),
                });
            }
        }
    }
    out.sort_by_key(|episode| (episode.season, episode.episode));
    Ok(out)
}

// ---------------------------------------------------------------- VOD as a Sources provider

/// Group name shown in the Sources window (like `Usenet` / `Easynews`).
pub const VOD_ADDON_NAME: &str = "IPTV";
pub const VOD_ADDON_ID: &str = "builtin:iptv";

/// These portals can list 150k+ movies; keep the parsed catalogs for a while so switching
/// between titles does not re-download tens of megabytes every time.
const CATALOG_TTL: Duration = Duration::from_secs(30 * 60);

#[derive(Clone)]
struct CatalogEntry {
    id: String,
    name: String,
    /// Direct movie URL; empty for a series (its episodes are fetched on demand).
    url: String,
}

#[derive(Clone)]
struct CachedCatalog {
    fetched: Instant,
    entries: Vec<CatalogEntry>,
}

type CatalogCache = Mutex<HashMap<String, CachedCatalog>>;

fn catalog_cache() -> &'static CatalogCache {
    static CACHE: OnceLock<CatalogCache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn catalog_key(portal: &Portal, section: Section) -> String {
    let kind = match section {
        Section::Live => "live",
        Section::Movies => "movies",
        Section::Series => "series",
    };
    format!(
        "{kind}|{}|{}|{}|{}",
        server(portal),
        portal.username,
        portal.password,
        portal.name
    )
}

async fn fetch_catalog(
    client: &AddonClient,
    portal: &Portal,
    section: Section,
) -> Result<Vec<CatalogEntry>, String> {
    let action = match section {
        Section::Movies => "get_vod_streams",
        Section::Series => "get_series",
        Section::Live => return Ok(Vec::new()),
    };
    let raw = client
        .get_text(&api(portal, action), true)
        .await
        .map_err(|error| error.to_string())?;
    let value: Value = serde_json::from_str(&raw).map_err(|error| error.to_string())?;
    let mut entries = Vec::new();
    for row in value.as_array().map(Vec::as_slice).unwrap_or_default() {
        let name = text(row, "name");
        if name.trim().is_empty() {
            continue;
        }
        match section {
            Section::Movies => {
                let id = text(row, "stream_id");
                if id.is_empty() {
                    continue;
                }
                let ext = {
                    let raw = text(row, "container_extension");
                    if raw.is_empty() {
                        "mp4".to_string()
                    } else {
                        raw
                    }
                };
                let url = format!(
                    "{}/movie/{}/{}/{}.{}",
                    server(portal),
                    enc(&portal.username),
                    enc(&portal.password),
                    enc(&id),
                    ext
                );
                entries.push(CatalogEntry { id, name, url });
            }
            Section::Series => {
                let id = text(row, "series_id");
                if id.is_empty() {
                    continue;
                }
                entries.push(CatalogEntry {
                    id,
                    name,
                    url: String::new(),
                });
            }
            Section::Live => {}
        }
    }
    Ok(entries)
}

async fn cached_catalog(
    client: &AddonClient,
    portal: &Portal,
    section: Section,
) -> Result<Vec<CatalogEntry>, String> {
    let key = catalog_key(portal, section);
    if let Some(cached) = catalog_cache()
        .lock()
        .ok()
        .and_then(|cache| cache.get(&key).cloned())
    {
        if cached.fetched.elapsed() < CATALOG_TTL {
            return Ok(cached.entries);
        }
    }
    let entries = fetch_catalog(client, portal, section).await?;
    if let Ok(mut cache) = catalog_cache().lock() {
        if cache.len() > 24 {
            cache.clear();
        }
        cache.insert(
            key,
            CachedCatalog {
                fetched: Instant::now(),
                entries: entries.clone(),
            },
        );
    }
    Ok(entries)
}

fn movie_stream(portal: &Portal, item: &CatalogEntry) -> Option<StreamItem> {
    let url = item.url.trim();
    if url.is_empty() {
        return None;
    }
    Some(StreamItem {
        name: Some(item.name.clone()),
        title: Some(item.name.clone()),
        description: Some(format!("{} · {}", VOD_ADDON_NAME, portal.name)),
        url: Some(url.to_string()),
        addon_name: VOD_ADDON_NAME.to_string(),
        addon_id: VOD_ADDON_ID.to_string(),
        stream_type: Some("iptv".to_string()),
        behavior_hints: StreamBehaviorHints::default(),
        ..Default::default()
    })
}

fn episode_stream(portal: &Portal, series: &CatalogEntry, episode: &Episode) -> Option<StreamItem> {
    let url = episode.url.trim();
    if url.is_empty() {
        return None;
    }
    let episode_title = episode.title.trim();
    let display = if episode_title.is_empty() {
        format!(
            "{} S{:02}E{:02}",
            series.name, episode.season, episode.episode
        )
    } else {
        format!(
            "{} S{:02}E{:02} — {}",
            series.name, episode.season, episode.episode, episode_title
        )
    };
    Some(StreamItem {
        name: Some(display.clone()),
        title: Some(display),
        description: Some(format!("{} · {}", VOD_ADDON_NAME, portal.name)),
        url: Some(url.to_string()),
        addon_name: VOD_ADDON_NAME.to_string(),
        addon_id: VOD_ADDON_ID.to_string(),
        stream_type: Some("iptv".to_string()),
        season: Some(episode.season),
        episode: Some(episode.episode),
        ..Default::default()
    })
}

async fn search_movies_in_portal(
    client: &AddonClient,
    portal: &Portal,
    matcher: &title_names::CatalogMatcher,
) -> Result<Vec<StreamItem>, String> {
    let items = cached_catalog(client, portal, Section::Movies).await?;
    let mut hits: Vec<(u8, CatalogEntry)> = items
        .into_iter()
        .filter_map(|item| matcher.score(&item.name).map(|score| (score, item)))
        .collect();
    if hits.is_empty() {
        return Ok(Vec::new());
    }
    // Keep the closest spelling(s): a different sequel or an unrelated title that merely starts
    // the same way must not bury the actual match.
    let best = hits.iter().map(|(score, _)| *score).max().unwrap_or(0);
    hits.retain(|(score, _)| *score == best);
    hits.sort_by(|a, b| a.1.name.to_lowercase().cmp(&b.1.name.to_lowercase()));
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (_, item) in hits {
        if !seen.insert(item.id.clone()) {
            continue;
        }
        if let Some(stream) = movie_stream(portal, &item) {
            out.push(stream);
            if out.len() >= 100 {
                break;
            }
        }
    }
    Ok(out)
}

async fn search_series_in_portal(
    client: &AddonClient,
    portal: &Portal,
    matcher: &title_names::CatalogMatcher,
    season: Option<i32>,
    episode: Option<i32>,
) -> Result<Vec<StreamItem>, String> {
    let items = cached_catalog(client, portal, Section::Series).await?;
    let mut hits: Vec<(u8, CatalogEntry)> = items
        .into_iter()
        .filter_map(|item| matcher.score(&item.name).map(|score| (score, item)))
        .collect();
    if hits.is_empty() {
        return Ok(Vec::new());
    }
    let best = hits.iter().map(|(score, _)| *score).max().unwrap_or(0);
    hits.retain(|(score, _)| *score == best);
    hits.sort_by(|a, b| a.1.name.to_lowercase().cmp(&b.1.name.to_lowercase()));
    let mut seen_series = HashSet::new();
    let matched: Vec<CatalogEntry> = hits
        .into_iter()
        .filter_map(|(_, item)| seen_series.insert(item.id.clone()).then_some(item))
        .take(8)
        .collect();
    let results = futures_util::future::join_all(matched.into_iter().map(|series| {
        let client = client.clone();
        let portal = portal.clone();
        async move {
            let episodes = fetch_episodes(&client, &portal, &series.id).await;
            (series, episodes)
        }
    }))
    .await;
    let mut seen_episodes = HashSet::new();
    let mut out = Vec::new();
    for (series, episodes) in results {
        let Ok(episodes) = episodes else { continue };
        for ep in episodes {
            if let Some(wanted) = season {
                if ep.season != i64::from(wanted) {
                    continue;
                }
            }
            if let Some(wanted) = episode {
                if ep.episode != i64::from(wanted) {
                    continue;
                }
            }
            if !seen_episodes.insert(ep.url.clone()) {
                continue;
            }
            if let Some(stream) = episode_stream(portal, &series, &ep) {
                out.push(stream);
                if out.len() >= 200 {
                    return Ok(out);
                }
            }
        }
    }
    Ok(out)
}

/// Searches every saved Xtream portal's movie or series catalog for one title and returns the
/// matching items as ordinary direct streams for the Sources window. `aliases` carries every
/// spelling of the work (localized, original, English/French translations, Franco) so Arabic
/// titles, dubbed copies and Latin catalog names all match.
pub async fn search_vod(
    client: &AddonClient,
    portals: &[Portal],
    content_type: &str,
    aliases: &[String],
    year: Option<i32>,
    season: Option<i32>,
    episode: Option<i32>,
) -> Result<Vec<StreamItem>, String> {
    if portals.is_empty() || aliases.is_empty() {
        return Ok(Vec::new());
    }
    let matcher = title_names::CatalogMatcher::new(aliases, year);
    let movies = content_type.eq_ignore_ascii_case("movie");
    let results = futures_util::future::join_all(portals.iter().map(|portal| {
        let client = client.clone();
        let portal = portal.clone();
        let matcher = matcher.clone();
        async move {
            let result = if movies {
                search_movies_in_portal(&client, &portal, &matcher).await
            } else {
                search_series_in_portal(&client, &portal, &matcher, season, episode).await
            };
            (portal.name, result)
        }
    }))
    .await;
    let mut out = Vec::new();
    let mut errors = Vec::new();
    let mut succeeded = false;
    for (name, result) in results {
        match result {
            Ok(items) => {
                succeeded = true;
                out.extend(items);
            }
            Err(error) => errors.push(format!("{name}: {error}")),
        }
    }
    if !succeeded && !errors.is_empty() {
        return Err(errors.join(" · "));
    }
    Ok(out)
}
