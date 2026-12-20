import { invoke, listenRegistered } from "./tauri";
import { message } from "./rustErrors";
import type {
  EpgView,
  MatchesView,
  SubtitleFont,
  SubtitleFontList,
  SubtitleList,
  AutoSyncStatus,
  WhisperStatus,
  TraktList,
  TraktResolvedList,
  TraktCommentsPage,
  PlexPin,
  SiloInfo,
  SiloCode,
  Moments,
  UpdateInfo,
  UpdateStatus,
  P2pStatus,
  TorrentPrepared,
  AddonPreview, AddonsView, Bootstrap, CatalogPage, CatalogGenres, Channel, ChannelList, M3uPlaylist, CssRect, Details, DiscordActivity, DownloadItem, DownloadRequest, DownloadsFolder, HistoryEntry, HistoryPage, HomeView, LibraryItem,
  AccountStatus, AvatarItem, PinResult, SyncPreview, PlaybackItem, PlayerCommand, ProfilesView, PlayerInfo, PlayerSnapshot, ProfileSettings, RemoteResume, SearchSection, StreamsSettings, StreamsSettingsView, ServerConnection, ServerLibrary, TorboxStatus, TraktDeviceStart, TrackingCredentialsView, TrackingPollResult, TrackingSyncResult, ShuffleView, SettingsView, StreamGroup, StreamPart,
  DiscoverPage, DiscoverView, DiscoverCatalog, SearchAddon, TmdbEntityPage, EditCollection, CollectionCatalogOption,
  WatchedItem,
  StreamBadgeRules,
  TmdbSettingsInput,
  TmdbSettingsView,
  DebridSettingsInput,
  DebridSettingsView,
  PluginsView,
  ParentalGuide,
  MdblistSettingsInput,
  MdblistSettingsView,
  MetaPreview, MetaVideo,
  TitleProgress,
} from "./types";

/** Outcome of a subtitle sync (the menu's message). */
export type AutoSyncResult = AutoSyncStatus;

// Session caches: the same catalog page or title is asked to the addons once, so scrolling back,
// returning to Home or reopening a title never repeats the request. Failures are not cached.
const pageCache = new Map<string, Promise<CatalogPage>>();
const detailsCache = new Map<string, Promise<Details>>();
/** Id of the current streamed stream search (the interface ignores older `streams-part` events). */
let streamsRequestId = 0;
const homeListeners = new Set<() => void>();

const remoteSettingsListeners = new Set<() => void>();
/** The account changed settings, the Home layout or the collections (not a change made in this app). */
export function onRemoteSettingsChanged(listener: () => void): () => void {
  remoteSettingsListeners.add(listener);
  return () => remoteSettingsListeners.delete(listener);
}

// Data epoch: changes when the active profile or its addons change. Every cache tied to them is
// dropped, and an answer started before the change is ignored by whoever compares the epoch.
let epoch = 0;
const epochListeners = new Set<(reason: "profile" | "addons") => void>();
export const dataEpoch = () => epoch;
function newEpoch(reason: "profile" | "addons") {
  epoch++;
  pageCache.clear();
  detailsCache.clear();
  epochListeners.forEach((l) => l(reason));
}
export function onDataEpoch(listener: (reason: "profile" | "addons") => void): () => void {
  epochListeners.add(listener);
  return () => epochListeners.delete(listener);
}

// What a sync brought from the account: addon changes reload the addon-based screens (data epoch);
// profile list changes (names, avatars, PIN) only refresh the profile list. Library, progress and
// watched changes arrive as `library-changed` (Library, Details, Continue watching re-read).
const profileListeners = new Set<() => void>();
export function onProfilesChanged(listener: () => void): () => void {
  profileListeners.add(listener);
  return () => profileListeners.delete(listener);
}
/** Reloads every screen of the active profile (after unlocking it with its PIN). */
export function reloadProfileData() {
  newEpoch("profile");
}
export function notifyRemoteChange(_profile: number, changed: string[]) {
  if (changed.includes("addons")) newEpoch("addons");
  if (changed.includes("profiles")) profileListeners.forEach((l) => l());
  if (changed.includes("collections") || changed.includes("home")) {
    pageCache.clear(); // "ocultar não lançados" may have changed
    homeListeners.forEach((l) => l());
  }
  if (["collections", "home", "settings"].some((k) => changed.includes(k))) remoteSettingsListeners.forEach((l) => l());
}

function cached<T>(cache: Map<string, Promise<T>>, key: string, load: () => Promise<T>): Promise<T> {
  let value = cache.get(key);
  if (!value) {
    value = load();
    value.catch(() => cache.delete(key));
    cache.set(key, value);
  }
  return value;
}

export const api = {
  bootstrap: () => invoke<Bootstrap>("app_bootstrap"),
  /** The host OS (`linux`, `windows`, `macos`…). */
  platform: () => invoke<string>("platform"),
  homeRows: () => invoke<HomeView>("home_rows"),
  /** Genre options of a Home catalog key, for "See all". */
  catalogGenres: (key: string) => invoke<CatalogGenres>("catalog_genres", { key }),
  /** `genre`: a collection folder's catalog filtered by genre; `surface` selects the custom-poster setting. */
  catalogPage: (key: string, skip: number | null, genre: string | null = null, surface: string = "home") =>
    cached(pageCache, `${key}#${genre ?? ""}#${skip ?? 0}#${surface}`, () => invoke<CatalogPage>("catalog_page", { key, skip, genre, surface })),
  /** Discover picker: the addons' listable catalogs + the catalog saved for this profile. */
  discoverSources: () => invoke<DiscoverView>("discover_sources"),
  /** Remembers the catalog chosen in Discover (per profile). */
  discoverSelect: (key: string) => invoke<void>("discover_select", { key }),
  /** One Discover page. `existingKeys` are `type:id` of the items already shown; `reset` starts a
   *  new catalog/genre. Paging rules (duplicate pages, full page) are applied by Rust. */
  discoverPage: (key: string, skip: number, reset: boolean, existingKeys: string[], duplicatePages: number, genre: string | null) =>
    invoke<DiscoverPage>("discover_page", { key, skip, reset, existingKeys, duplicatePages, genre }),
  /** One page of a TMDB collection source (`provider: "tmdb"` in a folder); `page` is 1-based. */
  tmdbSourcePage: (collectionId: string, folderId: string, sourceId: string, page: number) =>
    invoke<CatalogPage>("tmdb_source_page", { collectionId, folderId, sourceId, page }),
  /** One page of a Trakt folder source (`provider: "trakt"`); `page` is 1-based. */
  traktSourcePage: (collectionId: string, folderId: string, sourceId: string, page: number) =>
    invoke<CatalogPage>("trakt_source_page", { collectionId, folderId, sourceId, page }),
  traktSearchLists: (query: string) => invoke<TraktList[]>("trakt_search_lists", { query }),
  traktTrendingLists: () => invoke<TraktList[]>("trakt_trending_lists"),
  traktPopularLists: () => invoke<TraktList[]>("trakt_popular_lists"),
  traktResolveListInput: (input: string) => invoke<TraktResolvedList>("trakt_resolve_list_input", { input }),
  traktMyLists: () => invoke<TraktList[]>("trakt_my_lists"),
  traktComments: (contentType: string, id: string, page: number) =>
    invoke<TraktCommentsPage>("trakt_comments", { contentType, id, page }),
  trailerResolve: (key: string) => invoke<{ videoUrl: string; audioUrl: string | null }>("trailer_resolve", { key }),
  search: (query: string) => invoke<SearchSection[]>("search_all", { query }),
  /** Addons with search catalogs and whether this profile asks them. */
  searchAddons: () => invoke<SearchAddon[]>("search_addons"),
  searchAddonSet: (key: string, enabled: boolean) => invoke<SearchAddon[]>("search_addon_set", { key, enabled }),
  /** Catalogs that can be browsed in Descobrir (pages come from `catalogPage`). */
  discoverCatalogs: () => invoke<DiscoverCatalog[]>("discover_catalogs"),
  streamsSettings: () => invoke<StreamsSettingsView>("streams_settings"),
  streamsSettingsSet: (settings: StreamsSettings) => invoke<StreamsSettingsView>("streams_settings_set", { settings }),
  /** Trakt/Simkl OAuth app credentials (values never returned to the UI). */
  trackingCredentials: () => invoke<TrackingCredentialsView>("tracking_credentials"),
  trackingCredentialSet: (key: string, value: string) => invoke<TrackingCredentialsView>("tracking_credential_set", { key, value }),
  traktDeviceStart: () => invoke<TraktDeviceStart>("trakt_device_start"),
  traktDevicePoll: () => invoke<TrackingPollResult>("trakt_device_poll"),
  mdblistDeviceStart: () => invoke<TraktDeviceStart>("mdblist_device_start"),
  mdblistDevicePoll: () => invoke<TrackingPollResult>("mdblist_device_poll"),
  simklAuthorizeUrl: () => invoke<string>("simkl_authorize_url"),
  simklComplete: (code: string, stateValue: string) => invoke<boolean>("simkl_complete", { code, stateValue }),
  trackingDisconnect: (provider: string) => invoke<TrackingCredentialsView>("tracking_disconnect", { provider }),
  trackingResume: (contentId: string) => invoke<RemoteResume[]>("tracking_resume", { contentId }),
  trackingSync: (provider: string) => invoke<TrackingSyncResult>("tracking_sync", { provider }),
  /** Media servers (the user's own Jellyfin/Emby credentials stay on that server). */
  serverList: () => invoke<ServerConnection[]>("server_list"),
  serverAdd: (provider: string, address: string, username: string, password: string) =>
    invoke<ServerConnection>("server_add", { provider, address, username, password }),
  serverRemove: (id: string) => invoke<ServerConnection[]>("server_remove", { id }),
  serverLibraries: (id: string) => invoke<ServerLibrary[]>("server_libraries", { id }),
  serverCatalog: (id: string, libraryId: string, skip: number) => invoke<CatalogPage>("server_catalog", { id, libraryId, skip }),
  serverPlexPinStart: () => invoke<PlexPin>("server_plex_pin_start"),
  serverPlexPinPoll: (pinId: string) => invoke<string | null>("server_plex_pin_poll", { pinId }),
  serverPlexConnect: (accountToken: string) => invoke<ServerConnection>("server_plex_connect", { accountToken }),
  serverSiloDiscover: (address: string) => invoke<SiloInfo>("server_silo_discover", { address }),
  serverSiloLogin: (address: string, username: string, password: string) => invoke<ServerConnection>("server_silo_login", { address, username, password }),
  serverSiloCodeStart: (address: string) => invoke<SiloCode>("server_silo_code_start", { address }),
  serverSiloCodeConnect: (address: string, deviceCode: string) => invoke<ServerConnection | null>("server_silo_code_connect", { address, deviceCode }),
  serverStream: (connectionId: string, itemId: string) => invoke<string>("server_stream", { connectionId, itemId }),
  partyConfig: () => invoke<{ url: string; key: string }>("party_config"),
  skipCredentials: () => invoke<{ animeSkipClientId: string; introDbApiKey: string }>("skip_credentials"),
  skipCredentialsSet: (animeSkipClientId: string, introDbApiKey: string) =>
    invoke<{ animeSkipClientId: string; introDbApiKey: string }>("skip_credentials_set", { animeSkipClientId, introDbApiKey }),
  skipSubmitTiming: (session: number, segmentType: "intro" | "recap" | "outro", start: number, end: number) =>
    invoke<boolean>("skip_submit_timing", { session, segmentType, start, end }),
  /** The collection editor's collections and the addon catalogs a folder can use. */
  collectionsEdit: () => invoke<{ collections: EditCollection[]; catalogs: CollectionCatalogOption[] }>("collections_edit"),
  /** Saves the edited collections (unknown fields kept; TMDB/Trakt sources stay). */
  async collectionsSave(list: EditCollection[]): Promise<void> {
    await invoke<void>("collections_save", { collectionsList: list });
    pageCache.clear();
    homeListeners.forEach((l) => l());
  },
  /** Collections editor: the raw document is validated and saved by Rust. */
  collectionsEditorLoad: () => invoke<unknown>("collections_editor_load"),
  collectionsEditorSave: (value: unknown) => invoke<unknown>("collections_editor_save", { value }),
  /** Direct downloads: URLs and headers stay in Rust. */
  downloadList: () => invoke<DownloadItem[]>("download_list"),
  downloadFromStream: (key: string, progress: PlaybackItem) => invoke<DownloadItem>("download_from_stream", { key, progress }),
  downloadControl: (id: string, action: "pause" | "resume" | "retry" | "remove" | "clearCompleted") =>
    invoke<DownloadItem[]>("download_control", { id, action }),
  downloadPlay: (id: string, startSeconds: number | null) => invoke<PlayerInfo>("download_play", { id, startSeconds }),
  /** Episode shuffle settings and a random pick for one title. */
  shuffleView: (contentId: string, contentType: string) => invoke<ShuffleView>("shuffle_view", { contentId, contentType }),
  shuffleSet: (contentId: string, enabled: boolean, includeWatched: boolean) => invoke<ShuffleView>("shuffle_set", { contentId, enabled, includeWatched }),
  shufflePick: (contentId: string, contentType: string, surface: string, season: number | null, episode: number | null) =>
    invoke<MetaVideo | null>("shuffle_pick", { contentId, contentType, surface, currentSeason: season, currentEpisode: episode }),
  /** Discord Rich Presence (no-op when disabled in Settings). */
  discordActivity: (activity: DiscordActivity | null) => invoke<void>("discord_activity", { activity }),
  /** IMDb parents-guide warnings, only when enabled in Settings → Reprodução. */
  parentalGuide: (id: string) => invoke<ParentalGuide | null>("parental_guide", { id }),
  details: (contentType: string, id: string) =>
    cached(detailsCache, `${contentType}/${id}`, () => invoke<Details>("meta_details", { contentType, id })),
  /** Sources of a title. With `onPart`, every addon/scraper group is handed over as soon as it
   *  answers (`streams-part` event), so the list fills up while the slowest ones are still asked;
   *  the resolved value is the complete, ordered answer. */
  async streams(contentType: string, id: string, refresh = false, onPart?: (group: StreamGroup, order: number) => void): Promise<StreamGroup[]> {
    if (!onPart) return invoke<StreamGroup[]>("title_streams", { contentType, id, refresh, requestId: null });
    const requestId = ++streamsRequestId;
    const off = await listenRegistered<StreamPart>("streams-part", (part) => {
      if (part.requestId === requestId) onPart(part.group, part.order);
    });
    try {
      return await invoke<StreamGroup[]>("title_streams", { contentType, id, refresh, requestId });
    } finally {
      off();
    }
  },
  /** Settings → Services → TMDB (key and language). */
  tmdbSettings: () => invoke<TmdbSettingsView>("tmdb_settings"),
  tmdbSettingsSet: (settings: TmdbSettingsInput) => invoke<TmdbSettingsView>("tmdb_settings_set", { settings }),
  /** Settings → Services → MDBList Ratings. */
  mdblistSettings: () => invoke<MdblistSettingsView>("mdblist_settings"),
  mdblistSettingsSet: (settings: MdblistSettingsInput) => invoke<MdblistSettingsView>("mdblist_settings_set", { settings }),
  /** Settings → Services → Connected Services (debrid). */
  debridSettings: () => invoke<DebridSettingsView>("debrid_settings"),
  debridSettingsSet: (settings: DebridSettingsInput) => invoke<DebridSettingsView>("debrid_settings_set", { settings }),
  /** Badge rules imported in the original app (empty when it has none). */
  streamBadges: () => invoke<StreamBadgeRules>("stream_badge_rules"),
  /** TMDB "More Like This" of a title (empty without a TMDB key or when TMDB does not know it). */
  moreLikeThis: (contentType: string, id: string) => invoke<MetaPreview[]>("more_like_this", { contentType, id }),
  /** A person's, studio's or network's TMDB page ("their works"). */
  tmdbEntity: (kind: string, id: number) => invoke<TmdbEntityPage>("tmdb_entity", { kind, id }),
  tmdbEntityTitles: (kind: string, id: number, media: string, page: number) =>
    invoke<CatalogPage>("tmdb_entity_titles", { kind, id, media, page }),
  settingsGet: () => invoke<SettingsView>("settings_get"),
  /** Saves and returns what was stored (validated by Rust). `previous`: what was loaded before the
   *  edit, so only the edit is written. `profile`: the one edited. Home changes drop the cached pages. */
  async settingsSet(settings: ProfileSettings, previous?: ProfileSettings | null, profile?: number): Promise<ProfileSettings> {
    const saved = await invoke<ProfileSettings>("settings_set", { settings, previous: previous ?? null, profile: profile ?? null });
    pageCache.clear();
    homeListeners.forEach((l) => l());
    return saved;
  },
  /** Home re-reads its rows when the profile's Home settings change. */
  onHomeSettingsChanged(listener: () => void): () => void {
    homeListeners.add(listener);
    return () => homeListeners.delete(listener);
  },
  subtitleFonts: () => invoke<SubtitleFontList>("subtitle_fonts"),
  /** Opens the Windows file dialog; `null` = cancelled. */
  subtitleFontImport: () => invoke<SubtitleFont | null>("subtitle_font_import"),
  subtitleFontRemove: (id: string) => invoke<void>("subtitle_font_remove", { id }),
  subtitleFontData: (id: string) => invoke<ArrayBuffer>("subtitle_font_data", { id }),
  appMode: () => invoke<"app" | "selftest" | "uitest">("app_mode"),
  liveTvChannels: () => invoke<ChannelList>("livetv_channels"),
  /** Imports a public M3U playlist into the current session (for testing without an addon). */
  liveTvImportM3u: (url: string) => invoke<ChannelList>("livetv_import_m3u", { url }),
  /** Live TV → "Listas M3U" (kept encrypted by Rust). */
  m3uList: () => invoke<M3uPlaylist[]>("m3u_list"),
  m3uAdd: (name: string, source: string) => invoke<M3uPlaylist[]>("m3u_add", { name, source }),
  m3uRemove: (id: string) => invoke<M3uPlaylist[]>("m3u_remove", { id }),
  liveTvFallbackChannels: () => invoke<ChannelList>("livetv_fallback_channels"),
  liveTvFavorites: () => invoke<string[]>("livetv_favorites"),
  liveTvToggleFavorite: (key: string) => invoke<string[]>("livetv_toggle_favorite", { key }),
  /** Asks only the channel's own addon, only when the user picks the channel. */
  liveTvResolve: (key: string) => invoke<StreamGroup[]>("livetv_resolve", { key }),
  /** Today's ESPN fixtures with the installed channels whose EPG lists each match. */
  liveTvMatches: (channels: Channel[], tzOffsetMinutes: number) =>
    invoke<MatchesView>("livetv_matches", { channels, tzOffsetMinutes }),

  // Addons of the active profile (Settings → Addons). Every change starts a new data epoch.
  addonsList: () => invoke<AddonsView>("addons_list"),
  addonPreview: (address: string) => invoke<AddonPreview>("addon_preview", { address }),
  addonInstall: (key: string, trackingConsent: boolean) => changed("addons", invoke<AddonsView>("addon_install", { key, trackingConsent })),
  addonSetEnabled: (key: string, enabled: boolean) => changed("addons", invoke<AddonsView>("addon_set_enabled", { key, enabled })),
  addonRemove: (key: string) => changed("addons", invoke<AddonsView>("addon_remove", { key })),
  addonMove: (key: string, delta: number) => changed("addons", invoke<AddonsView>("addon_move", { key, delta })),
  addonRefresh: (key: string) => changed("addons", invoke<AddonsView>("addon_refresh", { key })),
  addonConfigure: (key: string) => invoke<void>("addon_configure", { key }),

  // Nuvio scraper plugins (manifest.json repositories). Adding/refreshing runs the sandbox.
  pluginsList: () => invoke<PluginsView>("plugins_list"),
  pluginsAdd: (url: string) => invoke<PluginsView>("plugins_add", { url }),
  pluginsRefresh: (key: string) => invoke<PluginsView>("plugins_refresh", { key }),
  pluginsSetEnabled: (enabled: boolean) => invoke<PluginsView>("plugins_set_enabled", { enabled }),
  pluginsSetScraperEnabled: (key: string, enabled: boolean) => invoke<PluginsView>("plugins_set_scraper_enabled", { key, enabled }),
  pluginsRemove: (key: string) => invoke<PluginsView>("plugins_remove", { key }),

  // Profiles. A switch closes the player in Rust and starts a new data epoch.
  profilesList: () => invoke<ProfilesView>("profiles_list"),
  /** Asks again whether the PIN was removed in Nuvio. */
  profilePinRefresh: (index: number) => invoke<ProfilesView>("profile_pin_refresh", { index }),
  /** The UI listens to the sync events: Rust starts the first sync. */
  appReady: () => invoke<void>("app_ready"),
  welcomeNeeded: () => invoke<boolean>("welcome_needed"),
  welcomeDone: () => invoke<void>("welcome_done"),
  /** After signing in: receives the account's data and joins it with this computer's. */
  accountConnect: (confirmOther: boolean) => invoke<AccountStatus>("account_connect", { confirmOther }),
  profileSwitch: (index: number) => changed("profile", invoke<ProfilesView>("profile_switch", { index })),
  profileCreate: (name: string, color: string, usesPrimaryAddons: boolean) => invoke<ProfilesView>("profile_create", { name, color, usesPrimaryAddons }),
  /** `avatarId`: an id of the account's catalog, "" for color and initial, undefined to keep it. */
  /** `avatarUrl`: the profile's own picture by address ("" removes it); left out = unchanged. */
  profileUpdate: (index: number, name: string, color: string, usesPrimaryAddons: boolean, avatarId?: string, avatarUrl?: string, addonsChanged = false) =>
    changed(addonsChanged ? "addons" : "profile", invoke<ProfilesView>("profile_update", { index, name, color, usesPrimaryAddons, avatarId: avatarId ?? null, avatarUrl: avatarUrl ?? null })),
  /** Validates a profile's PIN in Rust (account, or the offline hash) before opening it. */
  profileUnlock: (index: number, pin: string) => invoke<PinResult>("profile_unlock", { index, pin }),
  profilePinSet: (index: number, pin: string, currentPin: string | null) => invoke<ProfilesView>("profile_pin_set", { index, pin, currentPin }),
  profilePinClear: (index: number, currentPin: string | null) => invoke<ProfilesView>("profile_pin_clear", { index, currentPin }),

  // Nuvio account: the session stays in Rust (DPAPI); the UI only sees this status.
  accountStatus: () => invoke<AccountStatus>("account_status"),
  accountSignIn: (email: string, password: string) => invoke<AccountStatus>("account_sign_in", { email, password }),
  accountSignUp: (email: string, password: string) => invoke<{ signedIn: boolean; message: string }>("account_sign_up", { email, password }),
  accountSignOut: () => invoke<AccountStatus>("account_sign_out"),
  accountSyncNow: (confirmLink = false) => invoke<AccountStatus>("account_sync_now", { confirmLink }),
  /** Read-only comparison with the account (nothing is written). */
  accountSyncPreview: () => invoke<SyncPreview>("account_sync_preview"),
  avatarsCatalog: () => invoke<AvatarItem[]>("avatars_catalog"),
  profileDelete: (index: number) => changed("profile", invoke<ProfilesView>("profile_delete", { index })),

  // Library: NextGen's own data, no addon request.
  libraryFavoriteKeys: () => invoke<string[]>("library_favorite_keys"),
  libraryFavorites: () => invoke<LibraryItem[]>("library_favorites"),
  libraryToggleFavorite: (item: Omit<LibraryItem, "savedAtEpochMs">) => invoke<boolean>("library_toggle_favorite", { item }),
  libraryRemoveFavorite: (contentType: string, id: string) => invoke<boolean>("library_remove_favorite", { contentType, id }),
  libraryContinueWatching: () => invoke<HistoryEntry[]>("library_continue_watching"),
  /** The row completed with next episodes (asks the addons for the episode lists it lacks). */
  libraryNextUp: () => invoke<HistoryEntry[]>("library_next_up"),
  libraryHistory: (offset: number, limit: number) => invoke<HistoryPage>("library_history", { offset, limit }),
  /** Marks or unmarks a movie/episode as watched manually. */
  libraryToggleWatched: (item: WatchedItem) => invoke<boolean>("library_toggle_watched", { item }),
  libraryRemoveHistory: (key: string) => invoke<boolean>("library_remove_history", { key }),
  libraryTitleProgress: (id: string) => invoke<TitleProgress>("library_title_progress", { id }),
  /** Upstream account-downloads compatibility surface (maps to the local download commands). */
  downloadsList: () => invoke<DownloadItem[]>("download_list"),
  downloadsFolder: () => invoke<DownloadsFolder>("downloads_folder"),
  downloadsChooseFolder: () => invoke<DownloadsFolder>("downloads_choose_folder"),
  downloadsOpenFolder: () => invoke<void>("open_downloads_folder"),
  downloadStart: (request: DownloadRequest) => invoke<DownloadItem>("download_from_stream", { key: request.key, progress: request.playback }),
  downloadPause: (id: string) => invoke<DownloadItem[]>("download_control", { id, action: "pause" }),
  downloadResume: (id: string) => invoke<DownloadItem[]>("download_control", { id, action: "resume" }),
  downloadShow: (_id: string) => invoke<void>("open_downloads_folder"),
  downloadRemove: (id: string, _deleteFile?: boolean) => invoke<DownloadItem[]>("download_control", { id, action: "remove" }),
  torboxPrepare: (_key: string, _season?: number | null, _episode?: number | null) => invoke<void>("torbox_prepare"),
  torboxStatus: () => invoke<TorboxStatus>("torbox_status"),
  torboxSaveKey: (key: string) => invoke<TorboxStatus>("torbox_save_key", { key }),
  torboxRemoveKey: () => invoke<TorboxStatus>("torbox_remove_key"),
  openUrl: (url: string) => invoke<void>("open_url", { url }),
  /** URLs that opened this instance through `nuvio://` (Linux/Windows start a new instance). */
  deepLinkCurrent: () => invoke<string[]>("plugin:deep-link|get_current"),
  /** Opens an `externalUrl` source in the browser. */
  streamOpenExternal: (key: string) => invoke<void>("stream_open_external", { key }),

  /** `progress`: the movie/episode, so Rust saves its position (absent for live TV). */
  playStream: (key: string, startSeconds: number | null, progress: PlaybackItem | null = null, previousFinished = false) =>
    invoke<PlayerInfo>("stream_play", { key, startSeconds, progress, previousFinished }),
  playerSubtitles: (session: number) => invoke<SubtitleList>("player_subtitles", { session }),
  playerSubtitleLoad: (session: number, index: number) => invoke<void>("player_subtitle_load", { session, index }),
  playerSubtitleAutosync: (session: number) => invoke<AutoSyncResult>("player_subtitle_autosync", { session }),
  /** Aligns it with the speech heard in the video (only from its button); progress comes as
   *  `subtitle-sync-progress` events. */
  playerSubtitleSyncAudio: (session: number) => invoke<AutoSyncResult>("player_subtitle_sync_audio", { session }),
  playerSubtitleSyncCancel: (session: number) => invoke<void>("player_subtitle_sync_cancel", { session }).catch(() => {}),
  playerSubtitleSyncUndo: (session: number) => invoke<AutoSyncResult>("player_subtitle_sync_undo", { session }),
  whisperStatus: () => invoke<WhisperStatus>("whisper_status"),
  /** Downloads the speech model (progress as `whisper-progress` events) and turns sync by the words on. */
  whisperDownload: () => invoke<WhisperStatus>("whisper_download"),
  whisperCancel: () => invoke<void>("whisper_cancel").catch(() => {}),
  whisperSetEnabled: (enabled: boolean) => invoke<WhisperStatus>("whisper_set_enabled", { enabled }),
  whisperDelete: () => invoke<WhisperStatus>("whisper_delete"),
  playerSubtitleStyle: () => invoke<void>("player_subtitle_style"),
  playerMoments: (session: number) => invoke<Moments>("player_moments", { session }),
  playerCommand: (command: PlayerCommand) => invoke<void>("player_command", { command }).catch(() => {}),
  /** `rect` in CSS pixels; `null` = whole window. `holes` are cut out of the native video window
   *  on Linux, where the chrome cannot be painted over it. */
  playerRect: (rect: CssRect | null, holes: CssRect[] = []) =>
    invoke<void>("player_video_rect", { rect, holes, scale: window.devicePixelRatio }).catch(() => {}),
  playerSnapshot: () => invoke<PlayerSnapshot>("player_snapshot"),
  /** Linux only: the backend composites the page over the video (`XComposite` + `overlay-add`),
   *  so the page's video area must stay truly transparent instead of painting `--bg`. */
  playerComposite: () => invoke<boolean>("player_composite").catch(() => false),
  /** Dedicated Linux controls window: session bridge + enable flag (phase 2). */
  playerOverlayMode: () => invoke<boolean>("player_overlay_mode").catch(() => false),
  playerOverlaySync: (session: unknown) => invoke<void>("player_overlay_sync", { session }).catch(() => {}),
  playerOverlaySession: () => invoke<unknown>("player_overlay_session").catch(() => null),
  playerOverlayTechnique: () => invoke<string>("player_overlay_technique").catch(() => "cut"),
  /** Keeps the page (player keys) as the key-focus owner over the native video window. */
  playerFocus: () => invoke<void>("player_focus").catch(() => {}),
  playerClose: () => invoke<void>("player_close"),
  /** Starts the P2P engine for a torrent stream (rejects with `P2P_CONSENT_REQUIRED` while P2P is off). */
  torrentPrepare: (key: string) => invoke<TorrentPrepared>("torrent_prepare", { key }),
  torrentStop: () => invoke<void>("torrent_stop"),
  /** Program guide of one channel (cached in Rust until the current program ends). */
  liveTvEpg: (key: string, tzOffsetMinutes: number) => invoke<EpgView>("livetv_epg", { key, tzOffsetMinutes }),
  /** Fetches again the manifests and channels of the channel addons (all, or the ones named). */
  liveTvReload: (addonNames: string[] | null) => invoke<ChannelList>("livetv_reload", { addonNames }),
  updateStatus: () => invoke<UpdateStatus>("update_status"),
  /** Asks the release endpoint for a newer version (nothing downloaded). */
  updateCheck: () => invoke<UpdateInfo | null>("update_check"),
  /** Downloads, verifies the signature and runs the installer (the app then closes). */
  updateInstall: () => invoke<void>("update_install"),
  /** Resolves the YouTube trailer (only now, on the user's click) and opens it in the player. */
  trailerPlay: (key: string) => invoke<PlayerInfo>("trailer_play", { key }),
  p2pStatus: () => invoke<P2pStatus>("p2p_status"),
  p2pClearCache: () => invoke<number>("p2p_clear_cache"),
  p2pCacheSize: () => invoke<number>("p2p_cache_size"),
  pictureInPicture: (enabled: boolean, title: string) => invoke<void>("player_picture_in_picture", { enabled, title }),
  setFullscreen: (fullscreen: boolean) => invoke<boolean>("window_set_fullscreen", { fullscreen }),
};

async function changed<T>(reason: "profile" | "addons", call: Promise<T>): Promise<T> {
  const value = await call;
  newEpoch(reason);
  return value;
}

export function errorText(error: unknown): string {
  const raw = typeof error === "string" ? error : error instanceof Error ? error.message : "erro desconhecido";
  // Rust commands answer in Portuguese; message() handles both the exact dictionary and the
  // messages Rust builds with values (HTTP codes, engine output).
  return message(raw);
}
