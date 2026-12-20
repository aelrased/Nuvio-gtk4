//! Stream resolution shared by the shells: debrid, YouTube, the local relay and playback progress.
//!
//! The GTK4 client calls [`resolve_stream`] with a key from `services::streams::search`, gets a
//! playable URL (headers already handled) and starts a `PlayerSession`.

use crate::AppCore;
use crate::services;
use crate::streams;
use nuvio_core::stream::StreamItem;
use nuvio_store::library::PlaybackItem;

pub struct ResolvedSource {
    pub url: String,
    /// Usually empty: the local relay already applies them to every request.
    pub headers: Vec<(String, String)>,
    /// Separate audio track (YouTube adaptive playback).
    pub audio_url: Option<String>,
    pub torrent: bool,
}

/// The NNTP provider built from the Easynews login (the same account serves both).
fn easynews_nntp_provider(
    credentials: &services::easynews::Settings,
) -> services::usenet::Provider {
    services::usenet::Provider {
        id: "easynews".into(),
        name: "Easynews".into(),
        host: "secure-us.news.easynews.com".into(),
        port: 563,
        tls: true,
        username: credentials.username.clone(),
        password: credentials.password.clone(),
        connections: 20,
        enabled: true,
        priority: 1,
    }
}

/// Resolves one cached stream key into something the player can open.
///
/// Torrents without a connected debrid service need the P2P engine, which is phase 4 work; the
/// error says so instead of playing an unusable `magnet:` URL.
pub async fn resolve_stream(
    core: &AppCore,
    key: &str,
) -> Result<(ResolvedSource, StreamItem), String> {
    let stream = core
        .streams
        .get(key)
        .ok_or_else(|| "مصدر غير معروف (أعد البحث)".to_string())?;
    let kind = streams::kind_of(&stream);
    let profile = core.active_profile();
    if kind == streams::StreamKind::Usenet {
        let release = services::usenet::release_from_stream(&stream)?;
        let mut config = services::usenet::settings(&core.app_store, profile);
        // No NNTP provider saved (or none valid): fall back to the Easynews login, which is
        // the same account, instead of failing playback after the search already succeeded.
        if !config
            .providers
            .iter()
            .any(|provider| provider.enabled && provider.problem().is_none())
        {
            let credentials = services::easynews::settings(&core.app_store, profile);
            if credentials.usable() {
                config.providers.push(easynews_nntp_provider(&credentials));
            }
        }
        let url = services::usenet::open_release(&release, &config).await?;
        return Ok((
            ResolvedSource {
                url,
                headers: Vec::new(),
                audio_url: None,
                torrent: false,
            },
            stream,
        ));
    }
    if kind == streams::StreamKind::Easynews {
        let credentials = services::easynews::settings(&core.app_store, profile);
        let nzb_url = services::easynews::open_stream(&stream, &credentials).await?;
        let mut config = services::usenet::settings(&core.app_store, profile);
        // Always use the Easynews login that produced this search result. A stale NNTP provider in
        // the saved Usenet settings (old password, wrong host) must never override it.
        config.providers.clear();
        config.providers.push(easynews_nntp_provider(&credentials));
        let hit = services::easynews::hit_from_stream(&stream).ok();
        let usenet_release = services::usenet::Release {
            indexer_id: "easynews".into(),
            indexer_name: "Easynews".into(),
            title: stream.title.clone().unwrap_or_default(),
            nzb_url,
            size_bytes: stream.behavior_hints.video_size.unwrap_or(0),
            published: String::new(),
            imdb_id: None,
            tvdb_id: None,
            season: hit.as_ref().and_then(|hit| hit.season).or(stream.season),
            episode: hit.as_ref().and_then(|hit| hit.episode).or(stream.episode),
            category: String::new(),
        };
        let url = services::usenet::open_release_private(&usenet_release, &config).await?;
        return Ok((
            ResolvedSource {
                url,
                headers: Vec::new(),
                audio_url: None,
                torrent: false,
            },
            stream,
        ));
    }
    let direct = stream.playable_direct_url().unwrap_or_default();
    let is_share = services::debrid::is_share_url(direct);
    let use_debrid = matches!(
        kind,
        streams::StreamKind::Torrent | streams::StreamKind::Debrid
    ) || is_share;
    let mut providers = if use_debrid {
        services::debrid::available(&core.app_store, profile)
    } else {
        Vec::new()
    };
    if let Some(id) = stream.forced_debrid.as_deref() {
        providers.retain(|active| active.provider.id() == id);
    }

    let mut resolved: Option<String> = None;
    let mut last_error: Option<String> = None;
    for active in &providers {
        let attempt = if matches!(
            kind,
            streams::StreamKind::Torrent | streams::StreamKind::Debrid
        ) {
            services::debrid::resolve(active, &stream).await
        } else {
            services::debrid::unrestrict_share(active, direct)
                .await
                .ok_or_else(|| "ليست رابط مشاركة لهذه الخدمة.".to_string())
        };
        match attempt {
            Ok(link) => {
                resolved = Some(link);
                break;
            }
            Err(error) => {
                eprintln!("[playback] {} failed: {error}", active.provider.code());
                last_error = Some(error);
            }
        }
    }
    if use_debrid && resolved.is_none() && (kind == streams::StreamKind::Debrid || is_share) {
        return Err(
            last_error.unwrap_or_else(|| "لم يتمكن أي خدمة debrid من حل هذا المصدر.".into())
        );
    }
    let torrent = kind == streams::StreamKind::Torrent && resolved.is_none();

    let mut audio_url = None;
    let mut url = if let Some(link) = resolved {
        link
    } else if torrent {
        crate::p2p::prepare(core, key).await?.url
    } else if kind == streams::StreamKind::YouTube {
        let id = stream
            .yt_id
            .as_deref()
            .and_then(nuvio_core::youtube::video_id)
            .ok_or_else(|| "مصدر يوتيوب غير صالح.".to_string())?;
        let source = core.youtube.resolve(&id).await?;
        audio_url = source.audio_url;
        source.video_url
    } else {
        stream
            .playable_direct_url()
            .ok_or_else(|| "المصدر لا يحوي رابطاً قابلاً للتشغيل.".to_string())?
            .to_string()
    };

    let mut headers = if torrent {
        Vec::new()
    } else {
        stream.playback_request_headers()
    };
    // A player applies headers to the main URL only. When the addon needs them, put them on every
    // request through a local relay (HLS playlists and segments included).
    *core.relay.lock().expect("relay lock") = None;
    if !headers.is_empty() && std::env::var("NUVIO_RELAY").ok().as_deref() != Some("0") {
        let relay = nuvio_core::relay::Relay::start(url.clone(), headers.clone())
            .await
            .map_err(|error| format!("relay: {error}"))?;
        url = relay.url().to_string();
        *core.relay.lock().expect("relay lock") = Some(relay);
        headers = Vec::new();
    }

    Ok((
        ResolvedSource {
            url,
            headers,
            audio_url,
            torrent,
        },
        stream,
    ))
}

/// Video configuration of the active profile; `enhanced` is false for live TV and trailers.
pub fn video_config(core: &AppCore, enhanced: bool) -> nuvio_player::VideoConfig {
    let settings = core
        .app_store
        .profile_settings(core.active_profile())
        .map(|settings| settings.player)
        .unwrap_or_default();
    if enhanced {
        services::playback::video_config(&settings)
    } else {
        services::playback::video_config_unenhanced(&settings)
    }
}

/// Starts saving the position of `item` for the active profile.
pub fn start_progress(core: &AppCore, session: u64, item: PlaybackItem) {
    let profile = core.active_profile();
    let watched_percent = core
        .app_store
        .profile_settings(profile)
        .map(|settings| settings.player.watched_percent)
        .unwrap_or(90);
    core.progress.start(session, profile, item, watched_percent);
}

/// The display name of the addon/source last used (no URL).
pub fn remember_provider(item: &mut PlaybackItem, stream: &StreamItem) {
    item.provider_name = Some(stream.addon_name.clone());
    item.last_stream_title = stream.name.clone().or_else(|| stream.title.clone());
}

/// Skip service target of a playing title (IMDb or anime id).
pub fn skip_target(item: &PlaybackItem) -> Option<services::segments::Target> {
    let movie = item.content_type == "movie";
    services::segments::target(
        &item.parent_meta_id,
        &item.video_id,
        item.season_number.map(i64::from),
        item.episode_number.map(i64::from),
        movie,
    )
}

/// Intros/recaps/credits of a title, when the profile has the skip buttons on.
pub async fn skip_segments_for(
    core: &AppCore,
    item: &PlaybackItem,
) -> Vec<nuvio_core::skip::Segment> {
    let settings = core
        .app_store
        .profile_settings(core.active_profile())
        .map(|settings| settings.player)
        .unwrap_or_default();
    if !settings.skip_segments_enabled {
        return Vec::new();
    }
    let Some(target) = skip_target(item) else {
        return Vec::new();
    };
    let config = services::segments::SkipConfig {
        anime_skip_enabled: settings.anime_skip_enabled,
        anime_skip_client_id: String::new(),
    };
    let lists = services::segments::fetch(&core.client, &target, &config).await;
    let movie = item.content_type == "movie";
    nuvio_core::skip::merge(Vec::new(), lists, movie)
}

/// The following episode of a series (by season/episode order), with its playback item.
pub async fn next_episode(core: &AppCore, item: &PlaybackItem) -> Option<(PlaybackItem, String)> {
    if item.parent_meta_type != "series" || item.season_number.is_none() {
        return None;
    }
    let details = crate::api::details(core, &item.parent_meta_type, &item.parent_meta_id)
        .await
        .ok()?;
    let mut videos = details.meta.videos.clone();
    videos.sort_by_key(|video| (video.season.unwrap_or(0), video.episode.unwrap_or(0)));
    let current = videos.iter().position(|video| video.id == item.video_id)?;
    let video = videos.get(current + 1)?;
    let label = format!(
        "الحلقة التالية: S{:02}E{:02}",
        video.season.unwrap_or(0),
        video.episode.unwrap_or(0)
    );
    Some((
        PlaybackItem {
            content_type: details.meta.content_type.clone(),
            parent_meta_id: details.meta.id.clone(),
            parent_meta_type: details.meta.content_type.clone(),
            video_id: video.id.clone(),
            title: details.meta.name.clone(),
            logo: details.meta.logo.clone(),
            poster: details.meta.poster.clone(),
            background: details.meta.background.clone(),
            season_number: video.season.map(|season| season as i32),
            episode_number: video.episode.map(|episode| episode as i32),
            episode_title: Some(video.title.clone()),
            episode_thumbnail: video.thumbnail.clone(),
            release_info: details.meta.release_info.clone(),
            provider_name: None,
            last_stream_title: None,
            original_title: details.meta.original_name.clone(),
        },
        label,
    ))
}
