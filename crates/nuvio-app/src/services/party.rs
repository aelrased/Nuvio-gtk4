//! Watch Party: create/join a room by code and watch together, a faithful port of the
//! original's `features/party` (PartyModels/PartyApi/PartyChannel/PartyRepository/
//! PartySync/PartyClock/PartyChat in NuvioDesktop):
//!
//! - Rooms are server objects (`watch_party_create`/`_join`/`_preview`/… RPCs return a
//!   `PartySnapshot`); the realtime side is the private `watch-party:<id>` channel
//!   (`party_channel`), presence keyed by member id.
//! - Playback authority is sequenced: every publish bumps `seq`, ties break on member id,
//!   and the coordinator (host, or oldest online member) pauses the room while members
//!   are loading/buffering (3 s resume grace, 15 s wait limit).
//! - Drift correction follows `PartySync`: seek past 1500 ms, nudge rate ±5% between
//!   250 ms (80 ms to stop), 500 ms tolerance while paused.
//! - The host may share its resolved stream (`PartyStream` on the `stream` event);
//!   guests play it or match their own sources via `PartySource::matches`.
//! - Chat rides the `chat` broadcast plus `watch_party_send_message`/`_list_messages`
//!   history, merged by client id (optimistic send, exactly as the original).

use crate::services::party_channel::{spawn as spawn_channel, ChannelCmd, ChannelEvent, PartyChannelHandle};
use nuvio_core::stream::{StreamBehaviorHints, StreamItem, StreamProxyHeaders};
use nuvio_store::nextgen::AppStore;
use nuvio_sync::{Engine, ServerConfig};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{broadcast, mpsc, Mutex};

// --------------------------------------------------------------------------- models

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case", default)]
pub struct PartySource {
    pub info_hash: Option<String>,
    pub file_idx: Option<i64>,
    pub filename: Option<String>,
    pub video_size: Option<i64>,
    pub binge_group: Option<String>,
    pub addon_id: Option<String>,
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PartyMedia {
    #[serde(rename = "type")]
    pub kind: String,
    pub meta_id: String,
    pub meta_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub season: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub episode: Option<i64>,
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub episode_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poster: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<PartySource>,
}

impl PartyMedia {
    pub fn key(&self) -> String {
        party_media_key(&self.meta_type, &self.meta_id, self.season, self.episode)
    }
}

pub fn party_media_key(meta_type: &str, meta_id: &str, season: Option<i64>, episode: Option<i64>) -> String {
    [
        meta_type.to_lowercase(),
        meta_id.to_string(),
        season.map(|s| s.to_string()).unwrap_or_default(),
        episode.map(|e| e.to_string()).unwrap_or_default(),
    ]
    .join("|")
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct PartyStream {
    pub media_key: String,
    pub url: String,
    pub headers: Map<String, Value>,
    pub response_headers: Map<String, Value>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub addon_name: String,
    pub addon_id: String,
    pub addon_logo: Option<String>,
    pub filename: Option<String>,
    pub video_size: Option<i64>,
    pub binge_group: Option<String>,
    pub stream_type: Option<String>,
    pub badges: Vec<Value>,
    /// Host ClearKey pairs, carried for guests (the GTK player has no DRM path for them yet).
    pub clear_keys: Option<String>,
}

impl Default for PartyStream {
    fn default() -> Self {
        Self {
            media_key: String::new(),
            url: String::new(),
            headers: Map::new(),
            response_headers: Map::new(),
            name: None,
            description: None,
            addon_name: String::new(),
            addon_id: String::new(),
            addon_logo: None,
            filename: None,
            video_size: None,
            binge_group: None,
            stream_type: None,
            badges: Vec::new(),
            clear_keys: None,
        }
    }
}

impl PartyStream {
    pub fn to_stream_item(&self) -> StreamItem {
        let map = |value: &Map<String, Value>| -> Option<std::collections::BTreeMap<String, String>> {
            if value.is_empty() {
                return None;
            }
            Some(
                value
                    .iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                    .collect(),
            )
        };
        StreamItem {
            name: self.name.clone(),
            description: self.description.clone(),
            url: Some(self.url.clone()),
            addon_name: self.addon_name.clone(),
            addon_id: self.addon_id.clone(),
            addon_logo: self.addon_logo.clone(),
            stream_type: self.stream_type.clone(),
            behavior_hints: StreamBehaviorHints {
                binge_group: self.binge_group.clone(),
                video_size: self.video_size,
                filename: self.filename.clone(),
                proxy_headers: Some(StreamProxyHeaders {
                    request: map(&self.headers),
                    response: map(&self.response_headers),
                }),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

/// The host only shares playable http(s) URLs that are not local/private loopback targets.
/// (Ports the original's `^https?://(?!localhost|127\.|0\.0\.0\.0|\[::1])[^\s/]+` without
/// lookahead, which the `regex` crate does not support.)
pub fn is_shareable_stream_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://")) else {
        return false;
    };
    if rest.starts_with("localhost")
        || rest.starts_with("127.")
        || rest.starts_with("0.0.0.0")
        || rest.starts_with("[::1]")
    {
        return false;
    }
    matches!(rest.chars().next(), Some(c) if c != '/' && !c.is_whitespace())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PartyPlayback {
    pub seq: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_id: Option<String>,
    pub paused: bool,
    pub position_ms: i64,
    #[serde(default = "default_rate")]
    pub rate: f32,
    pub at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_key: Option<String>,
    #[serde(default)]
    pub waiting: bool,
}

fn default_rate() -> f32 {
    1.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PartyMember {
    pub id: String,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_color: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case", default)]
pub struct PartyPreview {
    pub media: Option<PartyMedia>,
    pub host: Option<PartyMember>,
    pub members: i64,
    pub max_members: i64,
    pub error: Option<String>,
}

impl PartyPreview {
    pub fn is_full(&self) -> bool {
        self.max_members >= 1 && self.max_members <= self.members
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PartyMemberStatus {
    #[default]
    Browsing,
    Loading,
    Buffering,
    Ready,
    Behind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PartyPresence {
    pub member_id: String,
    #[serde(default)]
    pub status: PartyMemberStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub behind_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PartyInfo {
    pub id: String,
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_member_id: Option<String>,
    #[serde(default)]
    pub host_only: bool,
    pub media: PartyMedia,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playback: Option<PartyPlayback>,
    #[serde(default = "default_max_members")]
    pub max_members: i64,
}

fn default_max_members() -> i64 {
    3
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct PartySnapshot {
    pub party: Option<PartyInfo>,
    pub members: Vec<PartyMember>,
    pub member_id: Option<String>,
    pub server_time_ms: Option<i64>,
    pub error: Option<String>,
    #[allow(dead_code)]
    pub ok: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PartyChatPayload {
    pub id: i64,
    pub member_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_color: Option<String>,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(default)]
    pub sent_at: i64,
    #[serde(default)]
    pub mine: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct PartyChatSendResult {
    pub message: Option<PartyChatPayload>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct PartyChatHistory {
    pub messages: Vec<PartyChatPayload>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartyError {
    NotFound,
    Full,
    Removed,
    Ended,
    RateLimited,
    SignInRequired,
    Unavailable,
    Network,
}

pub fn party_error_of(code: Option<&str>) -> Option<PartyError> {
    match code {
        None => None,
        Some("party_not_found") => Some(PartyError::NotFound),
        Some("party_full") => Some(PartyError::Full),
        Some("removed") | Some("not_member") => Some(PartyError::Removed),
        Some("party_ended") => Some(PartyError::Ended),
        Some("rate_limited") => Some(PartyError::RateLimited),
        Some("unavailable") => Some(PartyError::Unavailable),
        Some(_) => Some(PartyError::Network),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ActiveParty {
    pub id: String,
    pub code: String,
    pub member_id: String,
    pub host_member_id: Option<String>,
    pub members: Vec<PartyMember>,
    pub presence: HashMap<String, PartyPresence>,
    pub media: PartyMedia,
    pub max_members: i64,
    pub connected: bool,
    pub host_only: bool,
    pub sharing: bool,
}

impl ActiveParty {
    pub fn is_host(&self) -> bool {
        self.host_member_id.as_deref() == Some(self.member_id.as_str())
    }

    pub fn can_control(&self) -> bool {
        !self.host_only || self.is_host()
    }

    pub fn member(&self, id: &str) -> Option<&PartyMember> {
        self.members.iter().find(|member| member.id == id)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum PartyEvent {
    MemberJoined(String),
    MemberLeft(String),
    Removed,
    Ended,
    MediaChanged(PartyMedia),
    ControlChanged(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartyAction {
    Paused,
    Resumed,
    Seeked,
    Speed,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PartyNotice {
    pub name: String,
    pub action: PartyAction,
    pub position_ms: i64,
    pub rate: f32,
}

impl PartySource {
    /// Whether one of our own streams is the same source the party picked (host's source).
    pub fn matches(&self, stream: &StreamItem) -> bool {
        let hash = self.info_hash.as_deref().map(str::trim).filter(|h| !h.is_empty());
        let stream_hash = stream.info_hash.as_deref().map(|h| h.to_lowercase());
        if let (Some(hash), Some(stream_hash)) = (hash, stream_hash.map(|h| h.to_lowercase())) {
            let hash = hash.to_lowercase();
            let index_ok = match (self.file_idx, stream.file_idx) {
                (Some(a), Some(b)) => a == b,
                _ => true,
            };
            return hash == stream_hash && index_ok;
        }
        let file = self.filename.as_deref().map(str::trim).filter(|f| !f.is_empty());
        let stream_file = stream.behavior_hints.filename.as_deref().map(str::trim);
        if let (Some(file), Some(stream_file)) = (file, stream_file) {
            if !stream_file.is_empty() {
                return file.eq_ignore_ascii_case(stream_file);
            }
        }
        let label = self.name.as_deref().map(str::trim).filter(|n| !n.is_empty());
        match label {
            None => false,
            Some(label) => {
                stream.addon_id == self.addon_id.clone().unwrap_or_default()
                    && stream_label(stream).eq_ignore_ascii_case(label)
            }
        }
    }
}

fn stream_label(stream: &StreamItem) -> String {
    stream.name.clone().or_else(|| stream.title.clone()).unwrap_or_default().trim().to_string()
}

// --------------------------------------------------------------------------- codes

pub const PARTY_CODE_LENGTH: usize = 6;
const PARTY_CODE_ALPHABET: &str = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

pub fn normalize_party_code(input: &str) -> String {
    input
        .to_uppercase()
        .chars()
        .filter(|c| PARTY_CODE_ALPHABET.contains(*c))
        .collect()
}

pub fn is_valid_party_code(input: &str) -> bool {
    normalize_party_code(input).len() == PARTY_CODE_LENGTH
}

pub fn format_party_code(code: &str) -> String {
    let normalized = normalize_party_code(code);
    if normalized.len() == PARTY_CODE_LENGTH {
        format!("{} {}", &normalized[..3], &normalized[3..])
    } else {
        normalized
    }
}

/// Invite text link: the in-app deep link (the original uses it for custom servers).
pub fn party_invite_link(code: &str) -> String {
    format!("nuvio://party/{}", normalize_party_code(code))
}

// --------------------------------------------------------------------------- clock

/// Server-clock estimator (PartyClock): keeps the best (lowest round-trip) sample and
/// extrapolates with the monotonic clock; wall time until the first sample lands.
pub struct PartyClock {
    anchor: Option<(i64, Instant)>,
    best_round_trip_ms: i64,
}

impl Default for PartyClock {
    fn default() -> Self {
        Self {
            anchor: None,
            best_round_trip_ms: i64::MAX,
        }
    }
}

impl PartyClock {
    pub fn mark() -> Instant {
        Instant::now()
    }

    pub fn now_ms(&self) -> i64 {
        match self.anchor {
            Some((server_ms, mark)) => server_ms + mark.elapsed().as_millis() as i64,
            None => wall_now_ms(),
        }
    }

    pub fn add_sample(&mut self, server_ms: i64, sent_at: Instant) {
        let round_trip = sent_at.elapsed().as_millis() as i64;
        if round_trip > self.best_round_trip_ms {
            return;
        }
        self.best_round_trip_ms = round_trip;
        self.anchor = Some((server_ms + round_trip / 2, Instant::now()));
    }

    pub fn reset(&mut self) {
        self.anchor = None;
        self.best_round_trip_ms = i64::MAX;
    }
}

fn wall_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

// --------------------------------------------------------------------------- sync math

#[derive(Debug, Clone, PartialEq)]
pub enum PartyCorrection {
    InSync,
    Seek(i64),
    Nudge(f32),
}

#[derive(Debug, Clone, PartialEq)]
pub enum OwnSeek {
    Behind(i64),
    CatchUp,
    Blocked,
}

pub struct PartySync;

impl PartySync {
    pub const NUDGE_START_MS: i64 = 250;
    pub const NUDGE_STOP_MS: i64 = 80;
    pub const SEEK_THRESHOLD_MS: i64 = 1_500;
    pub const PAUSED_TOLERANCE_MS: i64 = 500;
    pub const NUDGE_FACTOR: f32 = 0.05;
    pub const SEEK_NOTICE_MS: i64 = 2_000;
    pub const REJOIN_GAP_MS: i64 = 2_000;
    pub const BEHIND_STEP_MS: i64 = 5_000;

    pub fn expected_position_ms(playback: &PartyPlayback, now_ms: i64, duration_ms: i64) -> i64 {
        let position = if playback.paused {
            playback.position_ms
        } else {
            let elapsed = (now_ms - playback.at).max(0);
            playback.position_ms + (elapsed as f32 * playback.rate) as i64
        };
        let clamped = position.max(0);
        if duration_ms > 0 {
            clamped.min(duration_ms)
        } else {
            clamped
        }
    }

    pub fn is_newer(candidate: &PartyPlayback, current: Option<&PartyPlayback>) -> bool {
        match current {
            None => true,
            Some(current) => {
                if candidate.seq != current.seq {
                    candidate.seq > current.seq
                } else {
                    candidate.member_id.as_deref().unwrap_or("") > current.member_id.as_deref().unwrap_or("")
                }
            }
        }
    }

    pub fn correction(
        local_position_ms: i64,
        expected_position_ms: i64,
        playback: &PartyPlayback,
        nudging: bool,
    ) -> PartyCorrection {
        let drift = local_position_ms - expected_position_ms;
        let distance = drift.abs();
        if playback.paused {
            return if distance > Self::PAUSED_TOLERANCE_MS {
                PartyCorrection::Seek(expected_position_ms)
            } else {
                PartyCorrection::InSync
            };
        }
        let threshold = if nudging { Self::NUDGE_STOP_MS } else { Self::NUDGE_START_MS };
        if distance > Self::SEEK_THRESHOLD_MS {
            PartyCorrection::Seek(expected_position_ms)
        } else if distance > threshold {
            let factor = if drift > 0 { 1.0 - Self::NUDGE_FACTOR } else { 1.0 + Self::NUDGE_FACTOR };
            PartyCorrection::Nudge(playback.rate * factor)
        } else {
            PartyCorrection::InSync
        }
    }

    pub fn coordinator_id(party: &ActiveParty) -> Option<String> {
        let mut online: HashSet<&str> = party.presence.keys().map(String::as_str).collect();
        online.insert(party.member_id.as_str());
        if let Some(host) = &party.host_member_id {
            if online.contains(host.as_str()) {
                return Some(host.clone());
            }
            if party.host_only {
                return Some(host.clone());
            }
        }
        party
            .members
            .iter()
            .find(|member| online.contains(member.id.as_str()))
            .map(|member| member.id.clone())
            .or_else(|| Some(party.member_id.clone()))
    }

    pub fn action_of(previous: Option<&PartyPlayback>, next: &PartyPlayback) -> Option<PartyAction> {
        let previous = previous?;
        if previous.waiting || next.waiting {
            return None;
        }
        if previous.media_key != next.media_key {
            return None;
        }
        if previous.paused != next.paused {
            return Some(if next.paused { PartyAction::Paused } else { PartyAction::Resumed });
        }
        if (previous.rate - next.rate).abs() > 0.01 {
            return Some(PartyAction::Speed);
        }
        if (next.position_ms - Self::expected_position_ms(previous, next.at, 0)).abs() > Self::SEEK_NOTICE_MS {
            return Some(PartyAction::Seeked);
        }
        None
    }

    pub fn own_seek(target_ms: i64, party_position_ms: i64, behind: bool) -> OwnSeek {
        if target_ms < party_position_ms - Self::REJOIN_GAP_MS {
            OwnSeek::Behind(target_ms)
        } else if behind {
            OwnSeek::CatchUp
        } else {
            OwnSeek::Blocked
        }
    }

    pub fn should_rejoin(gap_ms: i64, playing: bool) -> bool {
        playing && gap_ms <= Self::REJOIN_GAP_MS
    }

    pub fn reported_gap_ms(gap_ms: i64) -> i64 {
        (((gap_ms.max(0) + Self::BEHIND_STEP_MS / 2) / Self::BEHIND_STEP_MS) * Self::BEHIND_STEP_MS)
            .max(Self::BEHIND_STEP_MS)
    }

    pub fn waiting_member_ids(party: &ActiveParty, ignored: &HashSet<String>) -> Vec<String> {
        // Sorted: the original's map preserves join order, ours is a hash map; a stable
        // order keeps the "waiting for …" pill and tests deterministic.
        let mut waiting: Vec<String> = party
            .presence
            .values()
            .filter(|presence| presence.media_key.as_deref() == Some(party.media.key().as_str()))
            .filter(|presence| {
                presence.status == PartyMemberStatus::Loading
                    || presence.status == PartyMemberStatus::Buffering
            })
            .map(|presence| presence.member_id.clone())
            .filter(|id| !ignored.contains(id))
            .collect();
        waiting.sort();
        waiting
    }
}

// --------------------------------------------------------------------------- RPC client

#[derive(Clone)]
pub struct PartyApi {
    http: reqwest::Client,
}

impl Default for PartyApi {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug)]
enum RpcFail {
    /// PostgREST-style error code (e.g. `PGRST202` when `p_profile_index` is unsupported).
    Code(String),
    Other(String),
}

impl PartyApi {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(45))
            .user_agent(concat!("NuvioAstra/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("party http client");
        Self { http }
    }

    async fn rpc(
        &self,
        config: &ServerConfig,
        token: &str,
        function: &str,
        params: Value,
    ) -> Result<Value, RpcFail> {
        let response = self
            .http
            .post(format!("{}/rest/v1/rpc/{function}", config.url.trim_end_matches('/')))
            .header("apikey", &config.anon_key)
            .header("Authorization", format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .json(&params)
            .send()
            .await
            .map_err(|e| RpcFail::Other(e.to_string()))?;
        let status = response.status();
        let text = response.text().await.map_err(|e| RpcFail::Other(e.to_string()))?;
        let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if status.is_success() {
            Ok(value)
        } else {
            let code = value
                .get("code")
                .or_else(|| value.get("error_code"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            Err(RpcFail::Code(if code.is_empty() {
                format!("http{status}")
            } else {
                code
            }))
        }
    }

    async fn call(
        &self,
        config: &ServerConfig,
        token: &str,
        function: &str,
        params: Value,
    ) -> Result<PartySnapshot, RpcFail> {
        let value = self.rpc(config, token, function, params).await?;
        serde_json::from_value(value).map_err(|e| RpcFail::Other(e.to_string()))
    }

    /// create/join with `p_profile_index`, retrying without it on older servers (PGRST202).
    async fn call_with_profile(
        &self,
        config: &ServerConfig,
        token: &str,
        function: &str,
        profile_index: Option<i64>,
        mut params: Map<String, Value>,
    ) -> Result<PartySnapshot, RpcFail> {
        match profile_index {
            None => self.call(config, token, function, Value::Object(params)).await,
            Some(index) => {
                let mut with_profile = params.clone();
                with_profile.insert("p_profile_index".into(), json!(index));
                match self.call(config, token, function, Value::Object(with_profile)).await {
                    Err(RpcFail::Code(code)) if code == "PGRST202" => {
                        self.call(config, token, function, Value::Object(params)).await
                    }
                    other => other,
                }
            }
        }
    }

    fn identity_params(identity: &PartyIdentity) -> Map<String, Value> {
        let mut params = Map::new();
        params.insert("p_device_id".into(), json!(identity.device_id));
        params.insert("p_display_name".into(), json!(identity.display_name));
        params.insert("p_avatar_url".into(), json!(identity.avatar_url));
        params.insert("p_avatar_color".into(), json!(identity.avatar_color));
        params
    }

    pub async fn create(
        &self,
        config: &ServerConfig,
        token: &str,
        identity: &PartyIdentity,
        media: &PartyMedia,
        playback: Option<&PartyPlayback>,
    ) -> Result<PartySnapshot, RpcFail> {
        let mut params = Self::identity_params(identity);
        params.insert("p_media".into(), serde_json::to_value(media).unwrap_or(Value::Null));
        params.insert(
            "p_playback".into(),
            playback.map(|p| serde_json::to_value(p).unwrap_or(Value::Null)).unwrap_or(Value::Null),
        );
        self.call_with_profile(config, token, "watch_party_create", identity.profile_index, params)
            .await
    }

    pub async fn join(
        &self,
        config: &ServerConfig,
        token: &str,
        code: &str,
        identity: &PartyIdentity,
    ) -> Result<PartySnapshot, RpcFail> {
        let mut params = Self::identity_params(identity);
        params.insert("p_code".into(), json!(code));
        self.call_with_profile(config, token, "watch_party_join", identity.profile_index, params)
            .await
    }

    pub async fn preview(
        &self,
        config: &ServerConfig,
        token: Option<&str>,
        code: &str,
    ) -> Result<PartyPreview, RpcFail> {
        let bearer = token.unwrap_or(&config.anon_key);
        let value = self
            .rpc(config, bearer, "watch_party_preview", json!({ "p_code": code }))
            .await?;
        serde_json::from_value(value).map_err(|e| RpcFail::Other(e.to_string()))
    }

    pub async fn heartbeat(
        &self,
        config: &ServerConfig,
        token: &str,
        party_id: &str,
        device_id: &str,
    ) -> Result<PartySnapshot, RpcFail> {
        self.call(
            config,
            token,
            "watch_party_heartbeat",
            json!({ "p_party_id": party_id, "p_device_id": device_id }),
        )
        .await
    }

    pub async fn update(
        &self,
        config: &ServerConfig,
        token: &str,
        party_id: &str,
        device_id: &str,
        media: Option<&PartyMedia>,
        playback: Option<&PartyPlayback>,
    ) -> Result<PartySnapshot, RpcFail> {
        let mut params = json!({ "p_party_id": party_id, "p_device_id": device_id });
        if let Some(media) = media {
            params["p_media"] = serde_json::to_value(media).unwrap_or(Value::Null);
        }
        if let Some(playback) = playback {
            params["p_playback"] = serde_json::to_value(playback).unwrap_or(Value::Null);
        }
        self.call(config, token, "watch_party_update", params).await
    }

    pub async fn leave(
        &self,
        config: &ServerConfig,
        token: &str,
        party_id: &str,
        device_id: &str,
    ) -> Result<PartySnapshot, RpcFail> {
        self.call(
            config,
            token,
            "watch_party_leave",
            json!({ "p_party_id": party_id, "p_device_id": device_id }),
        )
        .await
    }

    pub async fn end(
        &self,
        config: &ServerConfig,
        token: &str,
        party_id: &str,
        device_id: &str,
    ) -> Result<PartySnapshot, RpcFail> {
        self.call(
            config,
            token,
            "watch_party_end",
            json!({ "p_party_id": party_id, "p_device_id": device_id }),
        )
        .await
    }

    pub async fn set_host_only(
        &self,
        config: &ServerConfig,
        token: &str,
        party_id: &str,
        device_id: &str,
        host_only: bool,
    ) -> Result<PartySnapshot, RpcFail> {
        self.call(
            config,
            token,
            "watch_party_set_host_only",
            json!({ "p_party_id": party_id, "p_device_id": device_id, "p_host_only": host_only }),
        )
        .await
    }

    pub async fn remove_member(
        &self,
        config: &ServerConfig,
        token: &str,
        party_id: &str,
        device_id: &str,
        member_id: &str,
    ) -> Result<PartySnapshot, RpcFail> {
        self.call(
            config,
            token,
            "watch_party_remove_member",
            json!({ "p_party_id": party_id, "p_device_id": device_id, "p_member_id": member_id }),
        )
        .await
    }

    pub async fn send_message(
        &self,
        config: &ServerConfig,
        token: &str,
        party_id: &str,
        device_id: &str,
        body: &str,
        client_id: &str,
    ) -> Result<PartyChatSendResult, RpcFail> {
        let value = self
            .rpc(
                config,
                token,
                "watch_party_send_message",
                json!({
                    "p_party_id": party_id,
                    "p_device_id": device_id,
                    "p_body": body,
                    "p_client_id": client_id,
                }),
            )
            .await?;
        serde_json::from_value(value).map_err(|e| RpcFail::Other(e.to_string()))
    }

    pub async fn list_messages(
        &self,
        config: &ServerConfig,
        token: &str,
        party_id: &str,
        device_id: &str,
        after: Option<i64>,
    ) -> Result<PartyChatHistory, RpcFail> {
        let mut params = json!({ "p_party_id": party_id, "p_device_id": device_id });
        if let Some(after) = after {
            params["p_after"] = json!(after);
        }
        let value = self.rpc(config, token, "watch_party_list_messages", params).await?;
        serde_json::from_value(value).map_err(|e| RpcFail::Other(e.to_string()))
    }

    pub async fn clock(&self, config: &ServerConfig, token: &str) -> Option<i64> {
        match self.rpc(config, token, "watch_party_clock", json!({})).await {
            Ok(value) => value.as_i64().or_else(|| value.as_str().and_then(|s| s.parse().ok())),
            Err(_) => None,
        }
    }

    pub async fn enabled(&self, config: &ServerConfig, token: &str) -> Option<bool> {
        match self.rpc(config, token, "watch_party_enabled", json!({})).await {
            Ok(value) => value
                .as_bool()
                .or_else(|| value.as_str().and_then(|s| s.parse::<bool>().ok())),
            Err(_) => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PartyIdentity {
    pub device_id: String,
    pub display_name: String,
    pub avatar_url: Option<String>,
    pub avatar_color: Option<String>,
    pub profile_index: Option<i64>,
}

// --------------------------------------------------------------------------- chat

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartyChatStatus {
    Sent,
    Sending,
    Failed,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PartyChatMessage {
    pub key: String,
    pub id: Option<i64>,
    pub member_id: String,
    pub name: String,
    pub avatar_url: Option<String>,
    pub avatar_color: Option<String>,
    pub body: String,
    pub sent_at: i64,
    pub mine: bool,
    pub client_id: Option<String>,
    pub status: PartyChatStatus,
}

const CHAT_MAX_LENGTH: usize = 500;
const CHAT_HISTORY_LIMIT: usize = 100;
const CHAT_MESSAGE_LIMIT: usize = 200;
const CHAT_CLIENT_ID_LENGTH: usize = 20;
const CHAT_CLIENT_ID_ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

struct ChatInner {
    room_party: Option<String>,
    own_member_ids: HashSet<String>,
    loaded: bool,
    open: bool,
    messages: Vec<PartyChatMessage>,
    unread: usize,
}

impl Default for ChatInner {
    fn default() -> Self {
        Self {
            room_party: None,
            own_member_ids: HashSet::new(),
            loaded: false,
            open: false,
            messages: Vec::new(),
            unread: 0,
        }
    }
}

fn new_client_id() -> String {
    // Time-derived PRNG mix is enough for a dedupe key (20 chars, like the original).
    let mut state = wall_now_ms() as u64 ^ 0x9E37_79B9_7F4A_7C15;
    (0..CHAT_CLIENT_ID_LENGTH)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            CHAT_CLIENT_ID_ALPHABET[(state % CHAT_CLIENT_ID_ALPHABET.len() as u64) as usize] as char
        })
        .collect()
}

fn payload_to_message(payload: &PartyChatPayload, own_ids: &HashSet<String>) -> PartyChatMessage {
    PartyChatMessage {
        key: format!("id:{}", payload.id),
        id: Some(payload.id),
        member_id: payload.member_id.clone(),
        name: payload.name.clone(),
        avatar_url: payload.avatar_url.clone(),
        avatar_color: payload.avatar_color.clone(),
        body: payload.body.clone(),
        sent_at: payload.sent_at,
        mine: payload.mine || own_ids.contains(&payload.member_id),
        client_id: payload.client_id.clone(),
        status: PartyChatStatus::Sent,
    }
}

/// `mergePartyChat` from the original, verbatim in behaviour.
fn merge_party_chat(
    current: &[PartyChatMessage],
    incoming: &[PartyChatMessage],
    replace_older: bool,
    limit: usize,
) -> (Vec<PartyChatMessage>, Vec<PartyChatMessage>) {
    let oldest_incoming = incoming.iter().filter_map(|m| m.id).min();
    let base: Vec<PartyChatMessage> = if replace_older {
        match oldest_incoming {
            Some(oldest) => current
                .iter()
                .filter(|m| m.id.is_none() || m.id.is_some_and(|id| id >= oldest))
                .cloned()
                .collect(),
            None => current.to_vec(),
        }
    } else {
        current.to_vec()
    };
    let mut confirmed: HashMap<i64, PartyChatMessage> = HashMap::new();
    let mut pending: Vec<PartyChatMessage> = Vec::new();
    for message in base {
        match message.id {
            Some(id) => {
                confirmed.insert(id, message);
            }
            None => pending.push(message),
        }
    }
    let mut added = Vec::new();
    let mut sorted: Vec<&PartyChatMessage> = incoming.iter().collect();
    sorted.sort_by_key(|m| m.id);
    for message in sorted {
        let Some(id) = message.id else { continue };
        if confirmed.contains_key(&id) {
            continue;
        }
        let local_idx = if message.mine {
            message
                .client_id
                .as_deref()
                .and_then(|client_id| pending.iter().position(|p| p.key == client_id))
        } else {
            None
        };
        if let Some(idx) = local_idx {
            let local = pending.remove(idx);
            let mut confirmed_message = message.clone();
            confirmed_message.key = local.key;
            confirmed.insert(id, confirmed_message);
        } else {
            confirmed.insert(id, message.clone());
            added.push(message.clone());
        }
    }
    let mut merged: Vec<PartyChatMessage> = confirmed.into_values().collect();
    merged.sort_by_key(|m| m.id);
    merged.extend(pending);
    let skip = merged.len().saturating_sub(limit);
    (merged.into_iter().skip(skip).collect(), added)
}

// --------------------------------------------------------------------------- service

const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(120);
const PERSIST_DELAY: Duration = Duration::from_millis(1500);
const COORDINATOR_TICK: Duration = Duration::from_millis(500);
const RESUME_GRACE: Duration = Duration::from_secs(3);
const WAIT_LIMIT: Duration = Duration::from_secs(15);
const CLOCK_SAMPLE_GAP: Duration = Duration::from_millis(400);
const CLOCK_SAMPLES: usize = 4;
const DEFAULT_NAME: &str = "Nuvio";

struct Inner {
    party: Option<ActiveParty>,
    playback: Option<PartyPlayback>,
    shared_stream: Option<PartyStream>,
    busy: bool,
    enabled: bool,
    clock: PartyClock,
    local_presence: Option<PartyPresence>,
    ignored_waiting: HashSet<String>,
    wait_started_at: Option<Instant>,
    resumed_at: Option<Instant>,
    rejoining: bool,
    channel: Option<PartyChannelHandle>,
    session_gen: u64,
    persist_gen: u64,
    presence_gen: u64,
    chat: ChatInner,
}

impl Default for Inner {
    fn default() -> Self {
        Self {
            party: None,
            playback: None,
            shared_stream: None,
            busy: false,
            enabled: true,
            clock: PartyClock::default(),
            local_presence: None,
            ignored_waiting: HashSet::new(),
            wait_started_at: None,
            resumed_at: None,
            rejoining: false,
            channel: None,
            session_gen: 0,
            persist_gen: 0,
            presence_gen: 0,
            chat: ChatInner::default(),
        }
    }
}

#[derive(Clone)]
pub struct PartyService {
    account: Arc<Engine>,
    store: AppStore,
    api: PartyApi,
    inner: Arc<Mutex<Inner>>,
    events: broadcast::Sender<PartyEvent>,
    notices: broadcast::Sender<PartyNotice>,
    runtime: tokio::runtime::Handle,
}

#[derive(Debug, Clone, Default)]
pub struct PartyState {
    pub party: Option<ActiveParty>,
    pub busy: bool,
}

impl PartyService {
    pub fn new(account: Arc<Engine>, store: AppStore, runtime: tokio::runtime::Handle) -> Self {
        let runtime_spawn = runtime.clone();
        let (events, _) = broadcast::channel(64);
        let (notices, _) = broadcast::channel(32);
        let service = Self {
            account,
            store,
            api: PartyApi::new(),
            inner: Arc::new(Mutex::new(Inner::default())),
            events,
            notices,
            runtime,
        };
        let refresh = service.clone();
        runtime_spawn.spawn(async move {
            refresh.refresh_enabled().await;
        });
        service
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<PartyEvent> {
        self.events.subscribe()
    }

    pub fn subscribe_notices(&self) -> broadcast::Receiver<PartyNotice> {
        self.notices.subscribe()
    }

    pub async fn state(&self) -> PartyState {
        let inner = self.inner.lock().await;
        PartyState {
            party: inner.party.clone(),
            busy: inner.busy,
        }
    }

    pub async fn playback(&self) -> Option<PartyPlayback> {
        self.inner.lock().await.playback.clone()
    }

    pub async fn shared_stream(&self) -> Option<PartyStream> {
        self.inner.lock().await.shared_stream.clone()
    }

    pub async fn enabled(&self) -> bool {
        self.inner.lock().await.enabled
    }

    /// Signed-in (non-anonymous) gate, like the original's `canUse`.
    pub async fn can_use(&self) -> bool {
        self.account.realtime_access().await.is_some()
    }

    pub fn now_ms(&self) -> i64 {
        // The clock lives behind the async mutex; the wall fallback is only used while
        // locked out briefly, matching the original's unsynced behaviour.
        match self.inner.try_lock() {
            Ok(inner) => inner.clock.now_ms(),
            Err(_) => wall_now_ms(),
        }
    }

    pub async fn create(&self, media: PartyMedia) -> Result<(), PartyError> {
        self.start(move |api, config, token, identity| async move {
            api.create(&config, &token, &identity, &media, None).await
        })
        .await
    }

    pub async fn join(&self, code: &str) -> Result<(), PartyError> {
        let code = normalize_party_code(code);
        self.start(move |api, config, token, identity| async move {
            api.join(&config, &token, &code, &identity).await
        })
        .await
    }

    pub async fn preview(&self, code: &str) -> PartyPreview {
        let code = normalize_party_code(code);
        let access = self.account.realtime_access().await;
        let (config, token) = match &access {
            Some(found) => found.clone(),
            None => match self.account.server_config() {
                Some(config) => {
                    let anon = config.anon_key.clone();
                    (config, anon)
                }
                None => return PartyPreview { error: Some("network".into()), ..Default::default() },
            },
        };
        match self.api.preview(&config, Some(&token), &code).await {
            Ok(preview) => preview,
            Err(_) => PartyPreview {
                error: Some("network".into()),
                ..Default::default()
            },
        }
    }

    pub fn leave(&self) {
        let service = self.clone();
        self.runtime.spawn(async move {
            let (party_id, device_id) = {
                let mut inner = service.inner.lock().await;
                let Some(party) = inner.party.take() else { return };
                let device_id = service.device_id();
                service.stop_session_locked(&mut inner);
                (party.id, device_id)
            };
            if let Some((config, token)) = service.account.realtime_access().await {
                let _ = service.api.leave(&config, &token, &party_id, &device_id).await;
            }
        });
    }

    pub fn end(&self) {
        let service = self.clone();
        self.runtime.spawn(async move {
            let Some((config, token)) = service.account.realtime_access().await else { return };
            let party_id = {
                let inner = service.inner.lock().await;
                inner.party.as_ref().map(|party| party.id.clone())
            };
            let Some(party_id) = party_id else { return };
            let device_id = service.device_id();
            if let Ok(snapshot) = service.api.end(&config, &token, &party_id, &device_id).await {
                if snapshot.error.is_none() {
                    let mut inner = service.inner.lock().await;
                    service.stop_session_locked(&mut inner);
                }
            }
        });
    }

    pub fn remove_member(&self, member_id: String) {
        let service = self.clone();
        self.runtime.spawn(async move {
            let Some((config, token)) = service.account.realtime_access().await else { return };
            let party_id = {
                let inner = service.inner.lock().await;
                inner.party.as_ref().map(|party| party.id.clone())
            };
            let Some(party_id) = party_id else { return };
            let device_id = service.device_id();
            if let Ok(snapshot) = service
                .api
                .remove_member(&config, &token, &party_id, &device_id, &member_id)
                .await
            {
                service.apply_snapshot(snapshot).await;
            }
        });
    }

    pub fn set_host_only(&self, enabled: bool) {
        let service = self.clone();
        self.runtime.spawn(async move {
            let (party_id, previous) = {
                let mut inner = service.inner.lock().await;
                let Some(party) = inner.party.as_mut() else { return };
                if !party.is_host() || party.host_only == enabled {
                    return;
                }
                let previous = party.host_only;
                party.host_only = enabled;
                (party.id.clone(), previous)
            };
            let applied = match service.account.realtime_access().await {
                Some((config, token)) => service
                    .api
                    .set_host_only(&config, &token, &party_id, &service.device_id(), enabled)
                    .await
                    .ok(),
                None => None,
            };
            match applied {
                Some(snapshot) if snapshot.party.is_some() => service.apply_snapshot(snapshot).await,
                _ => {
                    let mut inner = service.inner.lock().await;
                    if let Some(party) = inner.party.as_mut() {
                        party.host_only = previous;
                    }
                }
            }
        });
    }

    pub fn set_sharing(&self, enabled: bool) {
        let service = self.clone();
        self.runtime.spawn(async move {
            let should_clear = {
                let mut inner = service.inner.lock().await;
                let Some(party) = inner.party.as_mut() else { return };
                if !party.is_host() || party.sharing == enabled {
                    return;
                }
                party.sharing = enabled;
                !enabled
            };
            if should_clear {
                service.send_stream(None).await;
            }
        });
    }

    pub fn share_stream(&self, stream: Option<PartyStream>) {
        let service = self.clone();
        self.runtime.spawn(async move {
            {
                let inner = service.inner.lock().await;
                let Some(party) = &inner.party else { return };
                if !party.is_host() || !party.sharing || inner.shared_stream == stream {
                    return;
                }
            }
            service.send_stream(stream).await;
        });
    }

    pub fn publish_playback(&self, paused: bool, position_ms: i64, rate: f32) {
        let service = self.clone();
        self.runtime.spawn(async move {
            let at = service.now_ms();
            service.publish(paused, position_ms, rate, false, at).await;
        });
    }

    pub fn publish_media(&self, media: PartyMedia, position_ms: i64) {
        let service = self.clone();
        self.runtime.spawn(async move {
            let (party_id, same_content, current_media_key) = {
                let inner = service.inner.lock().await;
                let Some(party) = &inner.party else { return };
                if !party.is_host() {
                    return;
                }
                (party.id.clone(), media.key() == party.media.key(), party.media.key())
            };
            if media.key() == current_media_key {
                return;
            }
            let next = if same_content {
                service.playback().await
            } else {
                let at = service.now_ms();
                let mut inner = service.inner.lock().await;
                let Some(party) = inner.party.clone() else { return };
                let next = service.next_playback_locked(&mut inner, &party, false, position_ms, 1.0, false, &media.key(), at);
                inner.playback = Some(next.clone());
                Some(next)
            };
            {
                let mut inner = service.inner.lock().await;
                if let Some(party) = inner.party.as_mut() {
                    party.media = media.clone();
                }
            }
            if let Some((config, token)) = service.account.realtime_access().await {
                let device_id = service.device_id();
                if let Ok(snapshot) = service
                    .api
                    .update(&config, &token, &party_id, &device_id, Some(&media), next.as_ref())
                    .await
                {
                    service.apply_snapshot(snapshot).await;
                }
            }
        });
    }

    pub fn set_local_status(
        &self,
        status: PartyMemberStatus,
        media_key: Option<String>,
        behind_ms: Option<i64>,
    ) {
        let service = self.clone();
        self.runtime.spawn(async move {
            let (next, generation) = {
                let mut inner = service.inner.lock().await;
                let Some(party) = &inner.party else { return };
                let next = PartyPresence {
                    member_id: party.member_id.clone(),
                    status,
                    media_key: media_key.clone(),
                    behind_ms,
                };
                if inner.local_presence.as_ref() == Some(&next) {
                    return;
                }
                inner.local_presence = Some(next.clone());
                if next.status == PartyMemberStatus::Ready {
                    let own = next.member_id.clone();
                    inner.ignored_waiting.remove(&own);
                }
                if let Some(party) = inner.party.as_mut() {
                    party.presence.insert(next.member_id.clone(), next.clone());
                }
                inner.presence_gen += 1;
                (next, inner.presence_gen)
            };
            let service_delay = service.clone();
            service.runtime.spawn(async move {
                tokio::time::sleep(Duration::from_millis(250)).await;
                service_delay.send_status_throttled(next, generation).await;
            });
        });
    }

    async fn send_status_throttled(&self, presence: PartyPresence, generation: u64) {
        // The channel handle cannot be cloned out of the mutex; send while holding a
        // short lock section (the send itself is a non-blocking enqueue).
        let inner = self.inner.lock().await;
        if inner.presence_gen != generation {
            return;
        }
        if let Some(channel) = &inner.channel {
            channel.send("status", serde_json::to_value(&presence).unwrap_or(Value::Null));
        }
    }

    pub fn set_chat_open(&self, open: bool) {
        let service = self.clone();
        self.runtime.spawn(async move {
            let mut inner = service.inner.lock().await;
            inner.chat.open = open;
            if open {
                inner.chat.unread = 0;
            }
        });
    }

    pub fn send_chat(&self, text: &str) {
        let body: String = text.trim().chars().take(CHAT_MAX_LENGTH).collect();
        if body.is_empty() {
            return;
        }
        let service = self.clone();
        self.runtime.spawn(async move {
            let (party_id, message) = {
                let mut inner = service.inner.lock().await;
                let Some(party) = inner.party.clone() else { return };
                let party = &party;
                let me = party.members.iter().find(|m| m.id == party.member_id);
                let client_id = new_client_id();
                let message = PartyChatMessage {
                    key: client_id.clone(),
                    id: None,
                    member_id: party.member_id.clone(),
                    name: me.map(|m| m.display_name.clone()).unwrap_or_default(),
                    avatar_url: me.and_then(|m| m.avatar_url.clone()),
                    avatar_color: me.and_then(|m| m.avatar_color.clone()),
                    body: body.clone(),
                    sent_at: service.now_ms(),
                    mine: true,
                    client_id: Some(client_id),
                    status: PartyChatStatus::Sending,
                };
                inner.chat.messages.push(message.clone());
                (party.id.clone(), message)
            };
            service.deliver_chat(&party_id, message).await;
        });
    }

    pub fn retry_chat(&self, key: String) {
        let service = self.clone();
        self.runtime.spawn(async move {
            let (party_id, message) = {
                let mut inner = service.inner.lock().await;
                let Some(party_id) = inner.chat.room_party.clone() else { return };
                let Some(message) = inner
                    .chat
                    .messages
                    .iter_mut()
                    .find(|m| m.key == key && m.status == PartyChatStatus::Failed)
                else {
                    return;
                };
                message.status = PartyChatStatus::Sending;
                (party_id, message.clone())
            };
            service.deliver_chat(&party_id, message).await;
        });
    }

    async fn deliver_chat(&self, party_id: &str, message: PartyChatMessage) {
        let sent = match self.account.realtime_access().await {
            Some((config, token)) => self
                .api
                .send_message(&config, &token, party_id, &self.device_id(), &message.body, &message.key)
                .await
                .ok()
                .and_then(|result| result.message),
            None => None,
        };
        let mut inner = self.inner.lock().await;
        if inner.chat.room_party.as_deref() != Some(party_id) {
            return;
        }
        match sent {
            Some(payload) => {
                let converted = payload_to_message(&payload, &inner.chat.own_member_ids);
                self.apply_chat_locked(&mut inner, &[converted], false, false);
            }
            None => {
                if let Some(stored) = inner.chat.messages.iter_mut().find(|m| m.key == message.key && m.id.is_none()) {
                    stored.status = PartyChatStatus::Failed;
                }
            }
        }
    }

    fn apply_chat_locked(
        &self,
        inner: &mut Inner,
        payloads: &[PartyChatMessage],
        replace_older: bool,
        notify: bool,
    ) {
        let (merged, added) = merge_party_chat(&inner.chat.messages, payloads, replace_older, CHAT_MESSAGE_LIMIT);
        inner.chat.messages = merged;
        if notify && !inner.chat.open {
            let from_others = added.iter().filter(|m| !m.mine).count();
            inner.chat.unread += from_others;
        }
    }

    pub async fn chat_messages(&self) -> Vec<PartyChatMessage> {
        self.inner.lock().await.chat.messages.clone()
    }

    pub async fn chat_unread(&self) -> usize {
        self.inner.lock().await.chat.unread
    }

    fn device_id(&self) -> String {
        self.account.client_id()
    }

    fn identity(&self) -> PartyIdentity {
        let profile = self
            .store
            .profiles()
            .ok()
            .and_then(|doc| doc.profiles.iter().find(|p| p.index == doc.active).cloned());
        let name = profile
            .as_ref()
            .map(|p| p.name.trim().to_string())
            .filter(|n| !n.is_empty())
            .map(|n| n.chars().take(40).collect::<String>())
            .unwrap_or_else(|| DEFAULT_NAME.to_string());
        let avatar_url = profile
            .as_ref()
            .and_then(|p| p.avatar_url.clone())
            .filter(|url| url.starts_with("https://") && url.len() <= 512);
        let avatar_color = profile
            .as_ref()
            .map(|p| p.avatar_color_hex.clone())
            .filter(|c| is_hex_color(c));
        PartyIdentity {
            device_id: self.device_id(),
            display_name: name,
            avatar_url,
            avatar_color,
            profile_index: profile.map(|p| p.index),
        }
    }

    async fn refresh_enabled(&self) {
        let Some((config, token)) = self.account.realtime_access().await else { return };
        if let Some(enabled) = self.api.enabled(&config, &token).await {
            let mut inner = self.inner.lock().await;
            inner.enabled = enabled;
            if !enabled && inner.party.is_some() {
                drop(inner);
                self.finish(PartyEvent::Ended).await;
            }
        }
    }

    async fn start<F, Fut>(&self, request: F) -> Result<(), PartyError>
    where
        F: FnOnce(PartyApi, ServerConfig, String, PartyIdentity) -> Fut,
        Fut: std::future::Future<Output = Result<PartySnapshot, RpcFail>>,
    {
        {
            let inner = self.inner.lock().await;
            if !inner.enabled {
                return Err(PartyError::Unavailable);
            }
        }
        let Some((config, token)) = self.account.realtime_access().await else {
            return Err(PartyError::SignInRequired);
        };
        let identity = self.identity();
        let sent_at = PartyClock::mark();
        {
            let mut inner = self.inner.lock().await;
            if inner.busy {
                return Err(PartyError::Unavailable);
            }
            inner.busy = true;
        }
        let result = request(self.api.clone(), config.clone(), token, identity).await;
        let mut inner = self.inner.lock().await;
        inner.busy = false;
        let snapshot = match result {
            Ok(snapshot) => snapshot,
            Err(_) => return Err(PartyError::Network),
        };
        if let Some(error) = party_error_of(snapshot.error.as_deref()) {
            if error == PartyError::Unavailable {
                inner.enabled = false;
            }
            return Err(error);
        }
        let Some(party) = snapshot_to_active(&snapshot) else {
            return Err(PartyError::Network);
        };
        inner.clock.reset();
        if let Some(server_ms) = snapshot.server_time_ms {
            inner.clock.add_sample(server_ms, sent_at);
        }
        let playback = snapshot.party.as_ref().and_then(|info| info.playback.clone());
        self.start_session_locked(&mut inner, party, playback);
        Ok(())
    }

    fn start_session_locked(&self, inner: &mut Inner, party: ActiveParty, playback: Option<PartyPlayback>) {
        // Stop any previous session first (its tasks check the generation).
        inner.session_gen += 1;
        let generation = inner.session_gen;
        if let Some(old) = inner.channel.take() {
            old.close();
        }
        inner.local_presence = None;
        inner.ignored_waiting.clear();
        inner.wait_started_at = None;
        inner.resumed_at = None;
        inner.playback = playback.filter(|p| {
            p.media_key.is_none() || p.media_key.as_deref() == Some(party.media.key().as_str())
        });
        inner.party = Some(party.clone());
        inner.persist_gen += 1;
        inner.presence_gen += 1;

        // Chat room for this party (reset only on a party change, like the original).
        let room_changed = inner.chat.room_party.as_deref() != Some(party.id.as_str());
        if room_changed {
            let open = inner.chat.open;
            inner.chat = ChatInner::default();
            inner.chat.open = open;
        }
        inner.chat.room_party = Some(party.id.clone());
        inner.chat.own_member_ids.insert(party.member_id.clone());

        let service = self.clone();
        self.runtime.spawn(async move {
            service.chat_sync(generation).await;
        });
        let service = self.clone();
        self.runtime.spawn(async move {
            if let Some((config, token)) = service.account.realtime_access().await {
                let (event_tx, mut event_rx) = mpsc::unbounded_channel::<ChannelEvent>();
                let handle = spawn_channel(
                    party.id.clone(),
                    party.member_id.clone(),
                    config.url.clone(),
                    config.anon_key.clone(),
                    token,
                    event_tx,
                );
                {
                    let mut inner = service.inner.lock().await;
                    if inner.session_gen != generation {
                        handle.close();
                        return;
                    }
                    inner.channel = Some(handle);
                }
                while let Some(event) = event_rx.recv().await {
                    service.on_channel_event(generation, event).await;
                    let alive = service.inner.lock().await.session_gen == generation;
                    if !alive {
                        break;
                    }
                }
            }
        });
        let service = self.clone();
        self.runtime.spawn(async move {
            service.heartbeat_loop(generation).await;
        });
        let service = self.clone();
        self.runtime.spawn(async move {
            service.clock_refine_loop(generation).await;
        });
        let service = self.clone();
        self.runtime.spawn(async move {
            service.coordinator_loop(generation).await;
        });
    }

    fn stop_session_locked(&self, inner: &mut Inner) {
        inner.session_gen += 1;
        inner.persist_gen += 1;
        inner.presence_gen += 1;
        if let Some(channel) = inner.channel.take() {
            channel.close();
        }
        inner.local_presence = None;
        inner.playback = None;
        inner.shared_stream = None;
        inner.party = None;
        inner.wait_started_at = None;
        inner.resumed_at = None;
        let open = inner.chat.open;
        inner.chat = ChatInner::default();
        inner.chat.open = open;
    }

    async fn finish(&self, event: PartyEvent) {
        {
            let mut inner = self.inner.lock().await;
            if inner.party.is_none() {
                return;
            }
            self.stop_session_locked(&mut inner);
        }
        let _ = self.events.send(event);
    }

    async fn heartbeat_loop(&self, generation: u64) {
        loop {
            tokio::time::sleep(HEARTBEAT_INTERVAL).await;
            let party_id = {
                let inner = self.inner.lock().await;
                if inner.session_gen != generation {
                    return;
                }
                inner.party.as_ref().map(|party| party.id.clone())
            };
            let Some(party_id) = party_id else { return };
            let Some((config, token)) = self.account.realtime_access().await else { continue };
            let device_id = self.device_id();
            if let Ok(snapshot) = self.api.heartbeat(&config, &token, &party_id, &device_id).await {
                self.apply_snapshot(snapshot).await;
            }
        }
    }

    async fn clock_refine_loop(&self, generation: u64) {
        for _ in 0..CLOCK_SAMPLES {
            tokio::time::sleep(CLOCK_SAMPLE_GAP).await;
            if self.inner.lock().await.session_gen != generation {
                return;
            }
            let Some((config, token)) = self.account.realtime_access().await else { continue };
            let sent_at = PartyClock::mark();
            if let Some(server_ms) = self.api.clock(&config, &token).await {
                let mut inner = self.inner.lock().await;
                if inner.session_gen == generation {
                    inner.clock.add_sample(server_ms, sent_at);
                }
            }
        }
    }

    async fn coordinator_loop(&self, generation: u64) {
        loop {
            tokio::time::sleep(COORDINATOR_TICK).await;
            let action = {
                let mut inner = self.inner.lock().await;
                if inner.session_gen != generation {
                    return;
                }
                let Some(party) = inner.party.clone() else { return };
                if !party.connected {
                    continue;
                }
                if PartySync::coordinator_id(&party).as_deref() != Some(party.member_id.as_str()) {
                    inner.wait_started_at = None;
                    continue;
                }
                let Some(playback) = inner.playback.clone() else { continue };
                if playback.media_key.is_some()
                    && playback.media_key.as_deref() != Some(party.media.key().as_str())
                {
                    continue;
                }
                let waiting = PartySync::waiting_member_ids(&party, &inner.ignored_waiting);
                if !playback.paused {
                    let grace_over = inner
                        .resumed_at
                        .map(|at| at.elapsed() > RESUME_GRACE)
                        .unwrap_or(true);
                    if !waiting.is_empty() && grace_over {
                        let position = PartySync::expected_position_ms(
                            &playback,
                            inner.clock.now_ms(),
                            0,
                        );
                        CoordinatorAction::PauseForWaiting(position, playback.rate)
                    } else {
                        CoordinatorAction::None
                    }
                } else if playback.waiting {
                    let started = *inner.wait_started_at.get_or_insert_with(Instant::now);
                    if waiting.is_empty() || started.elapsed() > WAIT_LIMIT {
                        for id in &waiting {
                            inner.ignored_waiting.insert(id.clone());
                        }
                        CoordinatorAction::ResumeWaiting(playback.position_ms, playback.rate)
                    } else {
                        CoordinatorAction::None
                    }
                } else {
                    CoordinatorAction::None
                }
            };
            match action {
                CoordinatorAction::PauseForWaiting(position, rate) => {
                    self.publish(true, position, rate, true, self.now_ms()).await;
                    let mut inner = self.inner.lock().await;
                    inner.wait_started_at = Some(Instant::now());
                }
                CoordinatorAction::ResumeWaiting(position, rate) => {
                    self.publish(false, position, rate, false, self.now_ms()).await;
                }
                CoordinatorAction::None => {}
            }
        }
    }

    async fn on_channel_event(&self, generation: u64, event: ChannelEvent) {
        match event {
            ChannelEvent::Connected(connected) => self.on_connection(generation, connected).await,
            ChannelEvent::Message(name, payload) => self.on_message(generation, &name, payload).await,
            ChannelEvent::PresenceState(state) => {
                let mut inner = self.inner.lock().await;
                if inner.session_gen != generation {
                    return;
                }
                let Some(party) = inner.party.clone() else { return };
                let decoded: HashMap<String, PartyPresence> = state
                    .iter()
                    .map(|(key, value)| {
                        let presence: PartyPresence = serde_json::from_value(value.clone())
                            .unwrap_or_else(|_| PartyPresence {
                                member_id: key.clone(),
                                status: PartyMemberStatus::Browsing,
                                media_key: None,
                                behind_ms: None,
                            });
                        (key.clone(), PartyPresence { member_id: key.clone(), ..presence })
                    })
                    .collect();
                for (key, presence) in &decoded {
                    if presence.status == PartyMemberStatus::Ready && *key != party.member_id {
                        inner.ignored_waiting.remove(key);
                    }
                }
                if let Some(party) = inner.party.as_mut() {
                    for (key, presence) in decoded {
                        if key == party.member_id {
                            continue;
                        }
                        party.presence.insert(key, presence);
                    }
                }
            }
            ChannelEvent::PresenceDiff(joins, leaves) => {
                let needs_request = {
                    let mut inner = self.inner.lock().await;
                    if inner.session_gen != generation {
                        return;
                    }
                    let Some(party) = inner.party.clone() else { return };
                    let left: Vec<String> = leaves
                        .keys()
                        .filter(|key| **key != party.member_id && !joins.contains_key(*key))
                        .cloned()
                        .collect();
                    let decoded_joins: Vec<(String, PartyPresence)> = joins
                        .iter()
                        .map(|(key, value)| {
                            let decoded: PartyPresence = serde_json::from_value(value.clone())
                                .unwrap_or_else(|_| PartyPresence {
                                    member_id: key.clone(),
                                    status: PartyMemberStatus::Browsing,
                                    media_key: None,
                                    behind_ms: None,
                                });
                            (key.clone(), PartyPresence { member_id: key.clone(), ..decoded })
                        })
                        .collect();
                    for (key, presence) in &decoded_joins {
                        if presence.status == PartyMemberStatus::Ready {
                            inner.ignored_waiting.remove(key);
                        }
                    }
                    if let Some(party) = inner.party.as_mut() {
                        for key in &left {
                            party.presence.remove(key);
                        }
                        for (key, presence) in decoded_joins {
                            if key == party.member_id || party.presence.contains_key(&key) {
                                continue;
                            }
                            party.presence.insert(key, presence);
                        }
                    }
                    !left.is_empty()
                };
                if needs_request {
                    if let Some(party) = self.state().await.party {
                        self.request_state(&party).await;
                    }
                }
            }
        }
    }

    async fn on_connection(&self, generation: u64, connected: bool) {
        let party = {
            let mut inner = self.inner.lock().await;
            if inner.session_gen != generation {
                return;
            }
            let Some(party) = inner.party.as_mut() else { return };
            if !connected {
                let own = party.member_id.clone();
                party.connected = false;
                party.presence.retain(|key, _| key == &own);
                return;
            }
            party.connected = true;
            party.clone()
        };
        let presence = self.own_presence().await;
        {
            let inner = self.inner.lock().await;
            if let Some(channel) = &inner.channel {
                channel.track(serde_json::to_value(&presence).unwrap_or(Value::Null));
                channel.send("status", serde_json::to_value(&presence).unwrap_or(Value::Null));
            }
        }
        if let Some(current) = self.playback().await {
            self.channel_send("state", serde_json::to_value(&current).unwrap_or(Value::Null)).await;
        }
        if party.is_host() && party.sharing {
            if let Some(stream) = self.shared_stream().await {
                self.send_stream(Some(stream)).await;
            }
        }
        self.request_state(&party).await;
        self.chat_sync(generation).await;
        self.chat_retry_failed().await;
    }

    async fn own_presence(&self) -> PartyPresence {
        let inner = self.inner.lock().await;
        match (&inner.local_presence, &inner.party) {
            (Some(presence), _) => presence.clone(),
            (None, Some(party)) => PartyPresence {
                member_id: party.member_id.clone(),
                status: PartyMemberStatus::Browsing,
                media_key: None,
                behind_ms: None,
            },
            _ => PartyPresence {
                member_id: String::new(),
                status: PartyMemberStatus::Browsing,
                media_key: None,
                behind_ms: None,
            },
        }
    }

    async fn request_state(&self, party: &ActiveParty) {
        self.channel_send("state_request", json!({ "member_id": party.member_id })).await;
    }

    async fn channel_send(&self, event: &str, payload: Value) {
        let inner = self.inner.lock().await;
        if let Some(channel) = &inner.channel {
            channel.send(event, payload);
        }
    }

    async fn send_stream(&self, stream: Option<PartyStream>) {
        let party = {
            let mut inner = self.inner.lock().await;
            inner.shared_stream = stream.clone();
            inner.party.clone()
        };
        let Some(party) = party else { return };
        let payload = json!({
            "member_id": party.member_id,
            "stream": stream.map(|s| serde_json::to_value(&s).unwrap_or(Value::Null)).unwrap_or(Value::Null),
        });
        self.channel_send("stream", payload).await;
    }

    async fn on_message(&self, generation: u64, event: &str, payload: Value) {
        let party = {
            let inner = self.inner.lock().await;
            if inner.session_gen != generation {
                return;
            }
            inner.party.clone()
        };
        let Some(party) = party else { return };
        match event {
            "state" => {
                if let Ok(playback) = serde_json::from_value::<PartyPlayback>(payload) {
                    self.accept(playback).await;
                }
            }
            "state_request" => {
                if payload.get("member_id").and_then(Value::as_str) == Some(party.member_id.as_str()) {
                    return;
                }
                let presence = self.own_presence().await;
                self.channel_send("status", serde_json::to_value(&presence).unwrap_or(Value::Null)).await;
                if party.is_host() && party.sharing {
                    if let Some(stream) = self.shared_stream().await {
                        self.send_stream(Some(stream)).await;
                    }
                }
                if let Some(current) = self.playback().await {
                    self.channel_send("state", serde_json::to_value(&current).unwrap_or(Value::Null)).await;
                }
            }
            "status" => {
                if let Ok(presence) = serde_json::from_value::<PartyPresence>(payload) {
                    self.apply_status(presence).await;
                }
            }
            "control" => {
                let Some(host_only) = payload.get("host_only").and_then(Value::as_bool) else { return };
                let changed = {
                    let mut inner = self.inner.lock().await;
                    match inner.party.as_mut() {
                        Some(party) if party.host_only != host_only => {
                            party.host_only = host_only;
                            true
                        }
                        _ => false,
                    }
                };
                if changed && !party.is_host() {
                    let _ = self.events.send(PartyEvent::ControlChanged(host_only));
                }
            }
            "member_joined" => {
                let announce = payload.get("member_id").and_then(Value::as_str).map(str::to_string);
                self.refresh_members(announce).await;
            }
            "member_left" => {
                let member_id = payload.get("member_id").and_then(Value::as_str).map(str::to_string);
                let reason = payload.get("reason").and_then(Value::as_str).map(str::to_string);
                let host = payload.get("host_member_id").and_then(Value::as_str).map(str::to_string);
                self.on_member_left(member_id, reason, host).await;
            }
            "ended" => {
                if payload.get("reason").and_then(Value::as_str) == Some("disabled") {
                    let mut inner = self.inner.lock().await;
                    inner.enabled = false;
                }
                self.finish(PartyEvent::Ended).await;
            }
            "media" => {
                let media: Option<PartyMedia> = payload
                    .get("media")
                    .and_then(|value| serde_json::from_value(value.clone()).ok());
                let playback: Option<PartyPlayback> = payload
                    .get("playback")
                    .filter(|value| !value.is_null())
                    .and_then(|value| serde_json::from_value(value.clone()).ok());
                if let Some(media) = media {
                    self.apply_media(media, playback).await;
                }
            }
            "stream" => {
                if party.is_host()
                    || payload.get("member_id").and_then(Value::as_str) != party.host_member_id.as_deref()
                {
                    return;
                }
                let stream: Option<PartyStream> = payload
                    .get("stream")
                    .filter(|value| !value.is_null())
                    .and_then(|value| serde_json::from_value(value.clone()).ok())
                    .filter(|stream: &PartyStream| is_shareable_stream_url(&stream.url));
                let mut inner = self.inner.lock().await;
                inner.shared_stream = stream;
            }
            "chat" => {
                self.chat_receive(payload).await;
            }
            _ => {}
        }
    }

    async fn apply_status(&self, status: PartyPresence) {
        let mut inner = self.inner.lock().await;
        let Some(own_id) = inner.party.as_ref().map(|party| party.member_id.clone()) else { return };
        if status.member_id == own_id {
            return;
        }
        if status.status == PartyMemberStatus::Ready {
            inner.ignored_waiting.remove(&status.member_id);
        }
        if let Some(party) = inner.party.as_mut() {
            party.presence.insert(status.member_id.clone(), status);
        }
    }

    async fn on_member_left(&self, member_id: Option<String>, reason: Option<String>, host_member_id: Option<String>) {
        let Some(member_id) = member_id else { return };
        let party = {
            let inner = self.inner.lock().await;
            inner.party.clone()
        };
        let Some(party) = party else { return };
        if member_id == party.member_id {
            if reason.as_deref() == Some("removed") {
                self.finish(PartyEvent::Removed).await;
            } else {
                self.rejoin_or_finish().await;
            }
            return;
        }
        let name = party.member(&member_id).map(|m| m.display_name.clone());
        {
            let mut inner = self.inner.lock().await;
            if member_id == inner.party.as_ref().and_then(|p| p.host_member_id.as_ref()).map(|h| h.as_str()).unwrap_or("") {
                inner.shared_stream = None;
            }
            if let Some(party) = inner.party.as_mut() {
                party.members.retain(|m| m.id != member_id);
                party.presence.remove(&member_id);
                if let Some(host) = &host_member_id {
                    party.host_member_id = Some(host.clone());
                }
            }
            inner.ignored_waiting.remove(&member_id);
        }
        if let Some(name) = name {
            let _ = self.events.send(PartyEvent::MemberLeft(name));
        }
    }

    async fn refresh_members(&self, announce: Option<String>) {
        let party_id = {
            let inner = self.inner.lock().await;
            inner.party.as_ref().map(|party| party.id.clone())
        };
        let Some(party_id) = party_id else { return };
        let Some((config, token)) = self.account.realtime_access().await else { return };
        let device_id = self.device_id();
        if let Ok(snapshot) = self.api.heartbeat(&config, &token, &party_id, &device_id).await {
            self.apply_snapshot(snapshot).await;
            if let Some(announce_id) = announce {
                if announce_id != self.state().await.party.map(|p| p.member_id).unwrap_or_default() {
                    let name = self
                        .state()
                        .await
                        .party
                        .and_then(|party| party.member(announce_id.as_str()).map(|m| m.display_name.clone()));
                    if let Some(name) = name {
                        let _ = self.events.send(PartyEvent::MemberJoined(name));
                    }
                }
            }
        }
    }

    async fn apply_snapshot(&self, snapshot: PartySnapshot) {
        match snapshot.error.as_deref() {
            None => {}
            Some("not_member") => {
                self.rejoin_or_finish().await;
                return;
            }
            Some("party_ended") => {
                self.finish(PartyEvent::Ended).await;
                return;
            }
            Some(_) => return,
        }
        let Some(info) = snapshot.party.clone() else { return };
        let media_changed = {
            let mut inner = self.inner.lock().await;
            let Some(party) = inner.party.as_mut() else { return };
            let changed = info.media.key() != party.media.key();
            party.members = snapshot.members.clone();
            party.host_member_id = info.host_member_id.clone();
            party.max_members = info.max_members;
            party.host_only = info.host_only;
            let member_ids: HashSet<String> = party.members.iter().map(|m| m.id.clone()).collect();
            party.presence.retain(|key, _| member_ids.contains(key));
            changed
        };
        if media_changed {
            self.apply_media(info.media.clone(), info.playback.clone()).await;
        } else if let Some(playback) = info.playback {
            self.accept(playback).await;
        }
    }

    async fn apply_media(&self, media: PartyMedia, playback: Option<PartyPlayback>) {
        let changed = {
            let mut inner = self.inner.lock().await;
            let Some(party) = inner.party.as_mut() else { return };
            let changed = media.key() != party.media.key();
            party.media = media.clone();
            if changed {
                inner.playback = playback.clone().filter(|p| {
                    p.media_key.is_none() || p.media_key.as_deref() == Some(media.key().as_str())
                });
                if inner.shared_stream.as_ref().map(|s| s.media_key.as_str()) != Some(media.key().as_str()) {
                    inner.shared_stream = None;
                }
                inner.ignored_waiting.clear();
                inner.wait_started_at = None;
            }
            changed
        };
        if changed {
            let _ = self.events.send(PartyEvent::MediaChanged(media));
        } else if let Some(playback) = playback {
            self.accept(playback).await;
        }
    }

    async fn accept(&self, candidate: PartyPlayback) {
        let notice = {
            let mut inner = self.inner.lock().await;
            let Some(party) = inner.party.clone() else { return };
            if candidate.media_key.is_some()
                && candidate.media_key.as_deref() != Some(party.media.key().as_str())
            {
                return;
            }
            if party.host_only
                && candidate.member_id.as_deref() != party.host_member_id.as_deref()
            {
                return;
            }
            if !PartySync::is_newer(&candidate, inner.playback.as_ref()) {
                return;
            }
            let current = inner.playback.clone();
            if let Some(current) = &current {
                if current.paused && !candidate.paused {
                    inner.resumed_at = Some(Instant::now());
                    if current.waiting {
                        for id in PartySync::waiting_member_ids(&party, &HashSet::new()) {
                            inner.ignored_waiting.insert(id);
                        }
                    }
                }
            }
            inner.playback = Some(candidate.clone());
            if candidate.member_id.as_deref() == Some(party.member_id.as_str()) {
                None
            } else {
                PartySync::action_of(current.as_ref(), &candidate).and_then(|action| {
                    party
                        .member(candidate.member_id.as_deref().unwrap_or(""))
                        .map(|member| PartyNotice {
                            name: member.display_name.clone(),
                            action,
                            position_ms: candidate.position_ms,
                            rate: candidate.rate,
                        })
                })
            }
        };
        if let Some(notice) = notice {
            let _ = self.notices.send(notice);
        }
    }

    async fn publish(&self, paused: bool, position_ms: i64, rate: f32, waiting: bool, at: i64) {
        let (next, channel_alive) = {
            let mut inner = self.inner.lock().await;
            let Some(party) = inner.party.clone() else { return };
            if !party.can_control() {
                return;
            }
            let current = inner.playback.clone();
            if let Some(current) = &current {
                if current.paused && !paused {
                    inner.resumed_at = Some(Instant::now());
                    if current.waiting && !waiting {
                        for id in PartySync::waiting_member_ids(&party, &HashSet::new()) {
                            inner.ignored_waiting.insert(id);
                        }
                    }
                }
            }
            if !waiting {
                inner.wait_started_at = None;
            }
            let next = self.next_playback_locked(
                &mut inner,
                &party,
                paused,
                position_ms,
                rate,
                waiting,
                &party.media.key(),
                at,
            );
            inner.playback = Some(next.clone());
            (next, inner.channel.is_some())
        };
        let _ = channel_alive;
        self.channel_send("state", serde_json::to_value(&next).unwrap_or(Value::Null)).await;
        self.schedule_persist();
    }

    fn next_playback_locked(
        &self,
        inner: &Inner,
        party: &ActiveParty,
        paused: bool,
        position_ms: i64,
        rate: f32,
        waiting: bool,
        media_key: &str,
        at: i64,
    ) -> PartyPlayback {
        PartyPlayback {
            seq: inner.playback.as_ref().map(|p| p.seq).unwrap_or(0) + 1,
            member_id: Some(party.member_id.clone()),
            paused,
            position_ms: position_ms.max(0),
            rate: rate.clamp(0.25, 4.0),
            at,
            media_key: Some(media_key.to_string()),
            waiting,
        }
    }

    fn schedule_persist(&self) {
        let service = self.clone();
        self.runtime.spawn(async move {
            let (generation, party_id, playback) = {
                let mut inner = service.inner.lock().await;
                inner.persist_gen += 1;
                (
                    inner.persist_gen,
                    inner.party.as_ref().map(|party| party.id.clone()),
                    inner.playback.clone(),
                )
            };
            let (Some(party_id), Some(playback)) = (party_id, playback) else { return };
            tokio::time::sleep(PERSIST_DELAY).await;
            {
                let inner = service.inner.lock().await;
                if inner.persist_gen != generation {
                    return;
                }
            }
            if let Some((config, token)) = service.account.realtime_access().await {
                let device_id = service.device_id();
                if let Ok(snapshot) = service
                    .api
                    .update(&config, &token, &party_id, &device_id, None, Some(&playback))
                    .await
                {
                    service.apply_snapshot(snapshot).await;
                }
            }
        });
    }

    async fn rejoin_or_finish(&self) {
        let (code, old_member_id, old_party_id, generation) = {
            let inner = self.inner.lock().await;
            if inner.rejoining {
                return;
            }
            let Some(party) = &inner.party else { return };
            (party.code.clone(), party.member_id.clone(), party.id.clone(), inner.session_gen)
        };
        {
            let mut inner = self.inner.lock().await;
            inner.rejoining = true;
        }
        let identity = self.identity();
        let rejoined = match self.account.realtime_access().await {
            Some((config, token)) => self
                .api
                .join(&config, &token, &code, &identity)
                .await
                .ok()
                .and_then(|snapshot| snapshot_to_active(&snapshot).map(|party| (party, snapshot))),
            None => None,
        };
        let mut inner = self.inner.lock().await;
        inner.rejoining = false;
        if inner.session_gen != generation {
            return;
        }
        match rejoined {
            None => {
                drop(inner);
                self.finish(PartyEvent::Ended).await;
            }
            Some((party, _snapshot)) => {
                if party.member_id == old_member_id && party.id == old_party_id {
                    if let Some(current) = inner.party.as_mut() {
                        current.members = party.members.clone();
                        current.host_member_id = party.host_member_id.clone();
                    }
                } else {
                    let playback = inner.playback.clone();
                    self.start_session_locked(&mut inner, party, playback);
                }
            }
        }
    }

    async fn chat_sync(&self, generation: u64) {
        let (party_id, after) = {
            let inner = self.inner.lock().await;
            if inner.session_gen != generation {
                return;
            }
            let Some(party_id) = inner.chat.room_party.clone() else { return };
            let after = if inner.chat.loaded {
                inner.chat.messages.iter().rev().find_map(|m| m.id)
            } else {
                None
            };
            (party_id, after)
        };
        let Some((config, token)) = self.account.realtime_access().await else { return };
        let device_id = self.device_id();
        let Ok(history) = self.api.list_messages(&config, &token, &party_id, &device_id, after).await else {
            return;
        };
        let mut inner = self.inner.lock().await;
        if inner.session_gen != generation || inner.chat.room_party.as_deref() != Some(party_id.as_str()) || history.error.is_some() {
            return;
        }
        let first_load = !inner.chat.loaded;
        inner.chat.loaded = true;
        let payloads: Vec<PartyChatMessage> = history
            .messages
            .iter()
            .map(|payload| payload_to_message(payload, &inner.chat.own_member_ids))
            .collect();
        let replace_older = after.is_some() && history.messages.len() >= CHAT_HISTORY_LIMIT;
        self.apply_chat_locked(&mut inner, &payloads, replace_older, !first_load);
    }

    async fn chat_receive(&self, payload: Value) {
        let Ok(payload) = serde_json::from_value::<PartyChatPayload>(payload) else { return };
        let mut inner = self.inner.lock().await;
        if inner.chat.room_party.is_none() {
            return;
        }
        let message = payload_to_message(&payload, &inner.chat.own_member_ids);
        self.apply_chat_locked(&mut inner, &[message], false, true);
    }

    async fn chat_retry_failed(&self) {
        let failed: Vec<PartyChatMessage> = {
            let mut inner = self.inner.lock().await;
            inner
                .chat
                .messages
                .iter_mut()
                .filter(|m| m.status == PartyChatStatus::Failed)
                .map(|m| {
                    m.status = PartyChatStatus::Sending;
                    m.clone()
                })
                .collect()
        };
        let party_id = {
            let inner = self.inner.lock().await;
            inner.chat.room_party.clone()
        };
        let Some(party_id) = party_id else { return };
        for message in failed {
            self.deliver_chat(&party_id, message).await;
        }
    }
}

enum CoordinatorAction {
    None,
    PauseForWaiting(i64, f32),
    ResumeWaiting(i64, f32),
}

fn is_hex_color(value: &str) -> bool {
    value.len() == 7
        && value.starts_with('#')
        && value[1..].chars().all(|c| c.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn playback(
        seq: i64,
        paused: bool,
        position_ms: i64,
        rate: f32,
        at: i64,
        member_id: &str,
        waiting: bool,
    ) -> PartyPlayback {
        PartyPlayback {
            seq,
            member_id: Some(member_id.to_string()),
            paused,
            position_ms,
            rate,
            at,
            media_key: None,
            waiting,
        }
    }

    fn default_playback() -> PartyPlayback {
        playback(1, false, 10_000, 1.0, 1_000_000, "a", false)
    }

    fn party(member_id: &str, host: &str, online: &[&str]) -> ActiveParty {
        ActiveParty {
            id: "p".into(),
            code: "ABC234".into(),
            member_id: member_id.into(),
            host_member_id: Some(host.into()),
            members: ["a", "b", "c"]
                .iter()
                .map(|id| PartyMember {
                    id: id.to_string(),
                    display_name: id.to_uppercase(),
                    avatar_url: None,
                    avatar_color: None,
                })
                .collect(),
            presence: online
                .iter()
                .map(|id| {
                    (
                        id.to_string(),
                        PartyPresence {
                            member_id: id.to_string(),
                            status: PartyMemberStatus::Ready,
                            media_key: None,
                            behind_ms: None,
                        },
                    )
                })
                .collect(),
            media: PartyMedia {
                kind: "movie".into(),
                meta_id: "tt1".into(),
                meta_type: "movie".into(),
                video_id: None,
                season: None,
                episode: None,
                title: String::new(),
                episode_title: None,
                description: None,
                poster: None,
                background: None,
                logo: None,
                source: None,
            },
            max_members: 3,
            connected: true,
            host_only: false,
            sharing: false,
        }
    }

    #[test]
    fn playing_timeline_advances_with_rate() {
        let state = playback(1, false, 10_000, 1.5, 1_000_000, "a", false);
        assert_eq!(13_000, PartySync::expected_position_ms(&state, 1_002_000, 0));
    }

    #[test]
    fn paused_timeline_stays_put() {
        let state = playback(1, true, 10_000, 1.0, 1_000_000, "a", false);
        assert_eq!(10_000, PartySync::expected_position_ms(&state, 1_500_000, 0));
    }

    #[test]
    fn expected_position_is_clamped_to_duration() {
        let state = playback(1, false, 99_000, 1.0, 1_000_000, "a", false);
        assert_eq!(100_000, PartySync::expected_position_ms(&state, 1_010_000, 100_000));
    }

    #[test]
    fn clock_skew_before_anchor_does_not_rewind() {
        assert_eq!(10_000, PartySync::expected_position_ms(&default_playback(), 999_000, 0));
    }

    #[test]
    fn higher_sequence_wins_and_tie_breaks_on_member() {
        assert!(PartySync::is_newer(&playback(3, false, 0, 1.0, 0, "a", false), Some(&playback(2, false, 0, 1.0, 0, "a", false))));
        assert!(!PartySync::is_newer(&playback(2, false, 0, 1.0, 0, "a", false), Some(&playback(3, false, 0, 1.0, 0, "a", false))));
        assert!(PartySync::is_newer(&default_playback(), None));
        let first = playback(4, false, 0, 1.0, 0, "aaa", false);
        let second = playback(4, false, 0, 1.0, 0, "bbb", false);
        assert!(PartySync::is_newer(&second, Some(&first)));
        assert!(!PartySync::is_newer(&first, Some(&second)));
        assert!(!PartySync::is_newer(&first, Some(&first)));
    }

    #[test]
    fn small_drift_is_left_alone_and_large_seeks() {
        assert_eq!(PartyCorrection::InSync, PartySync::correction(10_200, 10_000, &default_playback(), false));
        assert_eq!(PartyCorrection::Seek(10_000), PartySync::correction(4_000, 10_000, &default_playback(), false));
    }

    #[test]
    fn ahead_slows_and_behind_speeds_up() {
        match PartySync::correction(10_600, 10_000, &default_playback(), false) {
            PartyCorrection::Nudge(rate) => assert!(rate < 1.0),
            other => panic!("expected nudge, got {other:?}"),
        }
        match PartySync::correction(9_400, 10_000, &default_playback(), false) {
            PartyCorrection::Nudge(rate) => assert!(rate > 1.0),
            other => panic!("expected nudge, got {other:?}"),
        }
    }

    #[test]
    fn nudging_keeps_going_until_close_enough() {
        assert!(matches!(
            PartySync::correction(10_150, 10_000, &default_playback(), true),
            PartyCorrection::Nudge(_)
        ));
        assert_eq!(PartyCorrection::InSync, PartySync::correction(10_050, 10_000, &default_playback(), true));
    }

    #[test]
    fn paused_room_only_seeks_when_noticeably_off() {
        let paused = playback(1, true, 10_000, 1.0, 1_000_000, "a", false);
        assert_eq!(PartyCorrection::InSync, PartySync::correction(10_300, 10_000, &paused, false));
        assert_eq!(PartyCorrection::Seek(10_000), PartySync::correction(12_000, 10_000, &paused, false));
    }

    #[test]
    fn host_coordinates_when_online() {
        assert_eq!(Some("a".to_string()), PartySync::coordinator_id(&party("b", "a", &["a", "b"])));
    }

    #[test]
    fn oldest_online_member_coordinates_when_host_is_away() {
        assert_eq!(Some("b".to_string()), PartySync::coordinator_id(&party("c", "a", &["b", "c"])));
    }

    #[test]
    fn host_only_keeps_coordination_with_host_when_host_is_away() {
        let mut p = party("c", "a", &["b", "c"]);
        p.host_only = true;
        assert_eq!(Some("a".to_string()), PartySync::coordinator_id(&p));
    }

    #[test]
    fn only_host_controls_in_host_only_party() {
        let p = party("b", "a", &["a", "b"]);
        assert!(p.can_control());
        let mut host_only = p.clone();
        host_only.host_only = true;
        assert!(!host_only.can_control());
        let mut host = host_only;
        host.member_id = "a".into();
        assert!(host.can_control());
    }

    #[test]
    fn action_detects_pause_resume_seek_and_speed() {
        let playing = playback(1, false, 10_000, 1.0, 1_000_000, "a", false);
        let paused = playback(2, true, 12_000, 1.0, 1_002_000, "a", false);
        assert_eq!(Some(PartyAction::Paused), PartySync::action_of(Some(&playing), &paused));
        assert_eq!(
            Some(PartyAction::Resumed),
            PartySync::action_of(Some(&paused), &playback(3, false, 12_000, 1.0, 1_003_000, "a", false))
        );
        let drifted = playback(2, false, 12_400, 1.0, 1_002_000, "a", false);
        assert_eq!(None, PartySync::action_of(Some(&playing), &drifted));
        let skipped = playback(2, false, 22_000, 1.0, 1_002_000, "a", false);
        assert_eq!(Some(PartyAction::Seeked), PartySync::action_of(Some(&playing), &skipped));
        let sped = playback(2, false, 10_000, 1.5, 1_000_500, "a", false);
        assert_eq!(Some(PartyAction::Speed), PartySync::action_of(Some(&playing), &sped));
    }

    #[test]
    fn action_ignores_waiting_and_first_state() {
        let playing = playback(1, false, 10_000, 1.0, 1_000_000, "a", false);
        let waiting = playback(2, true, 10_000, 1.0, 1_000_500, "a", true);
        assert_eq!(None, PartySync::action_of(None, &playing));
        assert_eq!(None, PartySync::action_of(Some(&playing), &waiting));
        assert_eq!(None, PartySync::action_of(Some(&waiting), &playback(3, false, 10_000, 1.0, 1_001_000, "a", false)));
    }

    #[test]
    fn waiting_ignores_other_titles_and_skipped_members() {
        let mut p = party("a", "a", &[]);
        let key = p.media.key();
        let presence = |id: &str, status: PartyMemberStatus, media_key: &str| PartyPresence {
            member_id: id.into(),
            status,
            media_key: Some(media_key.into()),
            behind_ms: None,
        };
        p.presence.insert("a".into(), presence("a", PartyMemberStatus::Ready, &key));
        p.presence.insert("b".into(), presence("b", PartyMemberStatus::Buffering, &key));
        p.presence.insert("c".into(), presence("c", PartyMemberStatus::Loading, "movie|tt2||"));
        p.presence.insert("d".into(), presence("d", PartyMemberStatus::Loading, &key));
        assert_eq!(vec!["b".to_string(), "d".to_string()], PartySync::waiting_member_ids(&p, &HashSet::new()));
        let ignored: HashSet<String> = ["d".to_string()].into_iter().collect();
        assert_eq!(vec!["b".to_string()], PartySync::waiting_member_ids(&p, &ignored));
    }

    #[test]
    fn members_behind_never_hold_up_the_party() {
        let mut p = party("a", "a", &[]);
        let key = p.media.key();
        p.presence.insert(
            "b".into(),
            PartyPresence { member_id: "b".into(), status: PartyMemberStatus::Behind, media_key: Some(key.clone()), behind_ms: Some(30_000) },
        );
        p.presence.insert(
            "c".into(),
            PartyPresence { member_id: "c".into(), status: PartyMemberStatus::Buffering, media_key: Some(key), behind_ms: None },
        );
        assert_eq!(vec!["c".to_string()], PartySync::waiting_member_ids(&p, &HashSet::new()));
    }

    #[test]
    fn behind_presence_survives_the_wire() {
        let presence = PartyPresence {
            member_id: "b".into(),
            status: PartyMemberStatus::Behind,
            media_key: Some("movie|tt1||".into()),
            behind_ms: Some(15_000),
        };
        let encoded = serde_json::to_string(&presence).unwrap();
        let decoded: PartyPresence = serde_json::from_str(&encoded).unwrap();
        assert_eq!(presence, decoded);
    }

    #[test]
    fn previews_read_the_server_reply() {
        let preview: PartyPreview = serde_json::from_str(
            r##"{"host":{"id":"h","avatar_url":null,"avatar_color":"#48B461","display_name":"Aju"},"media":{"type":"series","title":"Ted Lasso","season":1,"episode":6,"description":"Richmond plays Everton.","meta_id":"tt10986410","video_id":"tt10986410:1:6","meta_type":"series"},"members":1,"max_members":3}"##,
        )
        .unwrap();
        let media = preview.media.as_ref().unwrap();
        assert_eq!("Ted Lasso", media.title);
        assert_eq!(Some(6), media.episode);
        assert_eq!(Some("Richmond plays Everton.".to_string()), media.description);
        assert!(media.source.is_none());
        let host = preview.host.as_ref().unwrap();
        assert_eq!("h", host.id);
        assert_eq!("#48B461", host.avatar_color.as_deref().unwrap());
        assert!(!preview.is_full());
        assert!(PartyPreview { members: 3, ..preview.clone() }.is_full());

        let missing: PartyPreview = serde_json::from_str(r#"{"error":"party_not_found"}"#).unwrap();
        assert_eq!(Some(PartyError::NotFound), party_error_of(missing.error.as_deref()));
        assert!(missing.media.is_none());
    }

    #[test]
    fn codes_are_normalized_and_formatted() {
        assert_eq!("ABC234", normalize_party_code(" abc-234 "));
        assert!(is_valid_party_code("abc 234"));
        assert!(!is_valid_party_code("ABC10"));
        assert_eq!("ABC 234", format_party_code("abc234"));
    }

    #[test]
    fn media_key_ignores_source_details() {
        let mut first = party("a", "a", &[]).media;
        first.kind = "series".into();
        first.meta_type = "series".into();
        first.meta_id = "tt9".into();
        first.season = Some(1);
        first.episode = Some(2);
        first.source = Some(PartySource { info_hash: Some("x".into()), ..Default::default() });
        let mut second = first.clone();
        second.source = Some(PartySource { info_hash: Some("y".into()), ..Default::default() });
        second.title = "Other".into();
        assert_eq!(first.key(), second.key());
        let mut third = first.clone();
        third.episode = Some(3);
        assert_ne!(first.key(), third.key());
    }

    #[test]
    fn own_seek_rules() {
        assert_eq!(OwnSeek::Behind(50_000), PartySync::own_seek(50_000, 60_000, false));
        assert_eq!(OwnSeek::Behind(55_000), PartySync::own_seek(55_000, 60_000, true));
        assert_eq!(OwnSeek::CatchUp, PartySync::own_seek(59_000, 60_000, true));
        assert_eq!(OwnSeek::CatchUp, PartySync::own_seek(90_000, 60_000, true));
        assert_eq!(OwnSeek::Blocked, PartySync::own_seek(70_000, 60_000, false));
    }

    #[test]
    fn rejoin_and_reported_gap_rules() {
        assert!(PartySync::should_rejoin(1_500, true));
        assert!(PartySync::should_rejoin(-4_000, true));
        assert!(!PartySync::should_rejoin(1_500, false));
        assert!(!PartySync::should_rejoin(10_000, true));
        assert_eq!(5_000, PartySync::reported_gap_ms(1_200));
        assert_eq!(10_000, PartySync::reported_gap_ms(8_000));
        assert_eq!(80_000, PartySync::reported_gap_ms(81_900));
    }

    #[test]
    fn shareable_url_rejects_loopback() {
        assert!(is_shareable_stream_url("https://cdn.example.com/a.mkv"));
        assert!(is_shareable_stream_url("http://1.2.3.4/a.mkv"));
        assert!(!is_shareable_stream_url("http://localhost:8080/a.mkv"));
        assert!(!is_shareable_stream_url("http://127.0.0.1/a.mkv"));
        assert!(!is_shareable_stream_url("https://[::1]/a.mkv"));
        assert!(!is_shareable_stream_url("magnet:?xt=urn:btih:x"));
    }

    #[test]
    fn source_matches_by_hash_then_filename_then_label() {
        let mut stream = StreamItem {
            info_hash: Some("ABC123".into()),
            file_idx: Some(2),
            ..Default::default()
        };
        let by_hash = PartySource { info_hash: Some("abc123".into()), file_idx: Some(2), ..Default::default() };
        assert!(by_hash.matches(&stream));
        let wrong_file = PartySource { info_hash: Some("abc123".into()), file_idx: Some(3), ..Default::default() };
        assert!(!wrong_file.matches(&stream));

        stream.info_hash = None;
        stream.file_idx = None;
        stream.behavior_hints.filename = Some("Movie.2024.mkv".into());
        let by_name = PartySource { filename: Some("movie.2024.MKV".into()), ..Default::default() };
        assert!(by_name.matches(&stream));

        stream.behavior_hints.filename = None;
        stream.addon_id = "addon1".into();
        stream.name = Some("Source One".into());
        let by_label = PartySource { addon_id: Some("addon1".into()), name: Some("source one".into()), ..Default::default() };
        assert!(by_label.matches(&stream));
    }

    fn chat_message(id: Option<i64>, client_id: Option<&str>, mine: bool, body: &str) -> PartyChatMessage {
        PartyChatMessage {
            key: id.map(|i| format!("id:{i}")).unwrap_or_else(|| client_id.unwrap_or("k").to_string()),
            id,
            member_id: if mine { "me".into() } else { "other".into() },
            name: String::new(),
            avatar_url: None,
            avatar_color: None,
            body: body.into(),
            sent_at: 0,
            mine,
            client_id: client_id.map(str::to_string),
            status: PartyChatStatus::Sent,
        }
    }

    #[test]
    fn chat_merge_confirms_pending_and_dedupes() {
        let current = vec![chat_message(None, Some("abc"), true, "hi")];
        let incoming = vec![chat_message(Some(7), Some("abc"), true, "hi"), chat_message(Some(8), None, false, "yo")];
        let (merged, added) = merge_party_chat(&current, &incoming, false, 200);
        assert_eq!(2, merged.len());
        assert_eq!(Some(7), merged[0].id);
        assert_eq!("abc", merged[0].key);
        assert_eq!(1, added.len());
        assert_eq!(Some(8), added[0].id);
        // Re-applying the same history adds nothing and keeps order.
        let (merged2, added2) = merge_party_chat(&merged, &incoming, false, 200);
        assert_eq!(merged, merged2);
        assert!(added2.is_empty());
    }

    #[test]
    fn chat_merge_replace_older_and_limit() {
        let current: Vec<PartyChatMessage> = (1..=10).map(|i| chat_message(Some(i), None, false, "x")).collect();
        let incoming: Vec<PartyChatMessage> = (8..=12).map(|i| chat_message(Some(i), None, false, "x")).collect();
        let (merged, _) = merge_party_chat(&current, &incoming, true, 200);
        let ids: Vec<i64> = merged.iter().filter_map(|m| m.id).collect();
        assert_eq!(vec![8, 9, 10, 11, 12], ids);
        let (limited, _) = merge_party_chat(&merged, &incoming, false, 3);
        assert_eq!(vec![10, 11, 12], limited.iter().filter_map(|m| m.id).collect::<Vec<_>>());
    }
}

fn snapshot_to_active(snapshot: &PartySnapshot) -> Option<ActiveParty> {
    let info = snapshot.party.as_ref()?;
    let member_id = snapshot.member_id.clone()?;
    Some(ActiveParty {
        id: info.id.clone(),
        code: info.code.clone(),
        member_id,
        host_member_id: info.host_member_id.clone(),
        members: snapshot.members.clone(),
        presence: HashMap::new(),
        media: info.media.clone(),
        max_members: info.max_members,
        connected: false,
        host_only: info.host_only,
        sharing: false,
    })
}



