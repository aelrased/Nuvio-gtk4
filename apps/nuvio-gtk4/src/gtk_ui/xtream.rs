//! Xtream Codes portal support for Live TV (live, movies and series), like VyseTV's portal browser.
//!
//! The portal credentials live in the app data directory (`gtk-portals`); requests go through the
//! existing addon HTTP client. Portals are read-only for the UI once added.

use nuvio_app::services::livetv::Channel;
use nuvio_app::AppCore;
use nuvio_core::client::AddonClient;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Serialize, Deserialize)]
pub struct Portal {
    pub name: String,
    pub server: String,
    pub username: String,
    pub password: String,
}

#[derive(Clone, PartialEq, Eq, Debug)]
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
                let title = {
                    let title = text(row, "title");
                    if title.is_empty() { crate::gtk_ui::i18n::t_fmt("الحلقة {}", &[format!("{}", id)]) } else { title }
                };
                let season = text(row, "season").parse().unwrap_or(0);
                let episode = text(row, "episode").parse().unwrap_or(0);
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
