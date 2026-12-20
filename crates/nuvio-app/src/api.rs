//! Read-path orchestration shared by the Tauri commands and the GTK4 screens.
//!
//! These functions deliberately take `&AppCore`: no Tauri state, no GTK widgets.

use crate::core::AppCore;
use crate::services;
use nuvio_core::catalog::{CatalogPage, MetaPreview};
use nuvio_core::manifest::AddonManifest;
use nuvio_store::library::ProgressEntry;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeView {
    pub hero_enabled: bool,
    pub hero_sources: Vec<String>,
    pub rows: Vec<services::home::HomeRow>,
    pub continue_watching: Vec<ProgressEntry>,
    /// Next-episode cards from the cached episode lists (refreshed separately by the UI).
    pub next_up: Vec<nuvio_store::library::HistoryEntry>,
}

/// Home rows and continue-watching, without fetching each catalog page.
pub async fn home_view(core: &AppCore) -> Result<HomeView, String> {
    let loaded = core.addons.loaded().await?;
    let profile = loaded.profile;
    let settings = core
        .app_store
        .profile_settings(profile)
        .map_err(|error| error.to_string())?;
    let manifests = loaded.manifests.clone();
    let collections_json = core
        .app_store
        .collections(profile)
        .map_err(|error| error.to_string())?
        .unwrap_or_default();

    let tmdb_available = services::tmdb::collections_enabled(&core.app_store, profile);
    // Public Trakt lists need a client id, not a connected account (the original app does not
    // ask for Trakt sign-in to show them). A connected account keeps working as before.
    let trakt_available = services::tracking::connected(&core.app_store, profile, "trakt")
        || services::tracking::trakt_client_id(&core.app_store, profile).is_some();
    let collections = services::collections::views(
        &collections_json,
        &manifests,
        settings.home.show_catalog_type,
        tmdb_available,
        trakt_available,
    );

    let progress = core
        .app_store
        .progress(profile)
        .map_err(|error| error.to_string())?;
    let continue_watching = nuvio_store::library::continue_watching(
        &progress,
        nuvio_store::library::CONTINUE_WATCHING_LIMIT,
    );
    let next_up = core
        .app_store
        .next_up_seeds(profile, &progress)
        .map(|seeds| core.next_up.cards(profile, &seeds, &progress, nuvio_store::library::now_ms()))
        .unwrap_or_default();

    Ok(HomeView {
        hero_enabled: settings.home.hero_enabled,
        hero_sources: services::home::hero_sources(&manifests, &settings.home),
        rows: services::home::home_rows(&manifests, Some(&settings.home), &collections),
        continue_watching,
        next_up,
    })
}

/// Applies the profile's custom poster URL pattern to catalog items (`CustomPosterUrlRepository`).
/// `{imdb_id}`, `{tmdb_id}`, `{id}`, `{type}` and `{title}` are expanded; the original poster is
/// kept in `raw_poster_url` so the UI can fall back when a custom URL fails to load.
pub fn apply_custom_posters(core: &AppCore, items: &mut [MetaPreview], screen: &str) {
    let Ok(settings) = core.app_store.profile_settings(core.active_profile()) else {
        return;
    };
    let cards = &settings.player.cards;
    let pattern = cards.custom_poster_url_pattern.trim();
    if pattern.is_empty() || !cards.custom_poster_screens.iter().any(|value| value == screen) {
        return;
    }
    for item in items {
        let raw = item.id.trim();
        let imdb = raw.starts_with("tt").then(|| raw.split(':').next().unwrap_or(""));
        let tmdb = raw
            .strip_prefix("tmdb:")
            .map(|value| value.split(':').next().unwrap_or(""));
        let mut url = pattern.to_string();
        if let Some(id) = imdb {
            url = url.replace("{imdb_id}", id);
        }
        if let Some(id) = tmdb {
            url = url.replace("{tmdb_id}", id);
        }
        url = url
            .replace("{imdb_id}", "")
            .replace("{tmdb_id}", "")
            .replace("{id}", raw)
            .replace("{type}", &item.content_type)
            .replace("{title}", &item.name);
        if url.starts_with("http://") || url.starts_with("https://") {
            item.raw_poster_url = item.poster.clone();
            item.poster = Some(url);
        }
    }
}

/// One page of a Home catalog (`<manifestId>:<type>:<catalogId>`).
pub async fn catalog_page(
    core: &AppCore,
    key: &str,
    skip: Option<u32>,
    genre: Option<&str>,
) -> Result<CatalogPage, String> {
    let loaded = core.addons.loaded().await?;
    let mut parts = key.splitn(3, ':');
    let (manifest_id, content_type, catalog_id) = (
        parts.next().unwrap_or(""),
        parts.next().unwrap_or(""),
        parts.next().unwrap_or(""),
    );
    let (manifest, catalog) =
        services::collections::resolve_catalog(&loaded.manifests, manifest_id, content_type, catalog_id)
            .ok_or_else(|| "catalog not found".to_string())?;

    let mut page = core
        .addons
        .client
        .fetch_catalog_page(
            manifest,
            &catalog.content_type,
            &catalog.id,
            genre.filter(|value| !value.trim().is_empty()),
            skip,
        )
        .await
        .map_err(|error| error.to_string())?;

    let settings = core
        .app_store
        .profile_settings(loaded.profile)
        .map_err(|error| error.to_string())?;
    if settings.home.hide_unreleased_content {
        let today = services::home::today_iso();
        page.items
            .retain(|item| !services::home::is_unreleased(item, &today));
    }
    apply_custom_posters(core, &mut page.items, "home");
    Ok(page)
}

pub async fn search_all(core: &AppCore, query: &str) -> Result<Vec<services::search::SearchSection>, String> {
    let loaded = core.addons.loaded().await?;
    let mut sections = services::search::search(&core.addons.client, &loaded.manifests, query).await;
    for section in &mut sections {
        apply_custom_posters(core, &mut section.items, "search");
    }
    Ok(sections)
}

pub async fn details(
    core: &AppCore,
    content_type: &str,
    id: &str,
) -> Result<services::meta::Details, String> {
    let loaded = core.addons.loaded().await?;
    let mut details =
        services::meta::details(&core.client, &loaded.manifests, content_type, id).await?;
    // The original completes the addon's metadata with TMDB (Settings → Services). That is what
    // gives cast members their TMDB ids (so a person opens their works page) and fills studios and
    // networks (with ids and logos).
    let profile = core.active_profile();
    let settings = services::tmdb::settings(&core.app_store, profile);
    if let Some(access) = services::tmdb::access(&core.app_store, profile) {
        // A slow TMDB must not hold the details page: after 6 s the addon's data is shown as is.
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(6),
            services::tmdb::enrich(&core.client, &access, &settings, &mut details.meta, id),
        )
        .await;
        details.seasons = details.meta.seasons();
        details.trailer = nuvio_core::meta::select_trailer(&details.meta.trailers).cloned();
    }
    Ok(details)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EntityPage {
    pub header: services::tmdb::EntityHeader,
    pub items: Vec<MetaPreview>,
}

pub async fn tmdb_person(core: &AppCore, person_id: i64) -> Result<EntityPage, String> {
    let profile = core.active_profile();
    let access = services::tmdb::access(&core.app_store, profile)
        .ok_or_else(|| "TMDB key not configured".to_string())?;
    let (header, items) = services::tmdb::person_page(&core.client, &access, person_id).await?;
    Ok(EntityPage { header, items })
}

pub async fn tmdb_company(
    core: &AppCore,
    kind: &str,
    id: i64,
    media: services::tmdb::MediaType,
    page: u32,
) -> Result<CatalogPage, String> {
    let profile = core.active_profile();
    let access = services::tmdb::access(&core.app_store, profile)
        .ok_or_else(|| "TMDB key not configured".to_string())?;
    services::tmdb::company_titles(&core.client, &access, kind, id, media, page).await
}

/// The manifests of the active profile (for screens that build their own request list).
pub fn manifests(core: &AppCore) -> Vec<AddonManifest> {
    core.manifests()
}
