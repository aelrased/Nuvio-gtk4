//! Home collections (`CollectionModels.kt`, `HomeCollectionRowSection.kt`, `FolderDetailRepository.kt`).
//!
//! A collection is a Home row of folders; each folder has a cover (image, animated GIF/WebP or a
//! short video, or an emoji) and a list of sources. Sources of type `addon` are catalogs of the
//! profile's addons (resolved as `findCollectionCatalog`: the declared addon first, then any
//! enabled addon with the same catalog); TMDB and Trakt sources need services Astra does not have
//! and are skipped. The collections come from the account (`sync_pull_collections`, read only) or,
//! before the first sync, from the original app's own store (read only).

use super::addons::media_type_label;
use nuvio_core::manifest::{AddonCatalog, AddonManifest};
use nuvio_store::nextgen::AppStore;
use serde::{Deserialize, Serialize};
use serde_json::Value;

// ---------------------------------------------------------------- stored format (lenient)

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
struct StoredCollection {
    id: String,
    title: String,
    backdrop_image_url: Option<String>,
    pin_to_top: bool,
    view_mode: String,
    show_all_tab: bool,
    folders: Vec<StoredFolder>,
}

impl Default for StoredCollection {
    fn default() -> Self {
        Self {
            id: String::new(),
            title: String::new(),
            backdrop_image_url: None,
            pin_to_top: false,
            view_mode: "TABBED_GRID".into(),
            show_all_tab: true,
            folders: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
struct StoredFolder {
    id: String,
    title: String,
    cover_image_url: Option<String>,
    focus_gif_url: Option<String>,
    focus_gif_enabled: bool,
    cover_emoji: Option<String>,
    tile_shape: String,
    hide_title: bool,
    sources: Vec<StoredSource>,
    catalog_sources: Vec<StoredSource>,
    hero_backdrop_url: Option<String>,
    title_logo_url: Option<String>,
}

impl Default for StoredFolder {
    fn default() -> Self {
        Self {
            id: String::new(),
            title: String::new(),
            cover_image_url: None,
            focus_gif_url: None,
            focus_gif_enabled: true,
            cover_emoji: None,
            tile_shape: "poster".into(),
            hide_title: false,
            sources: Vec::new(),
            catalog_sources: Vec::new(),
            hero_backdrop_url: None,
            title_logo_url: None,
        }
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
struct StoredSource {
    id: Option<String>,
    provider: Option<String>,
    addon_id: Option<String>,
    #[serde(rename = "type")]
    content_type: Option<String>,
    catalog_id: Option<String>,
    genre: Option<String>,
    /// TMDB sources: media type, source kind, sort and discover filters.
    media_type: Option<String>,
    tmdb_source_type: Option<String>,
    sort_by: Option<String>,
    sort_how: Option<String>,
    tmdb_id: Option<i64>,
    /// Trakt folder sources: only the numeric public list id is persisted.
    trakt_list_id: Option<i64>,
    filters: Option<super::tmdb::Filters>,
    name: Option<String>,
    title: Option<String>,
}

/// Validation of an edited collections document (`CollectionRepository.validateImportModel`).
/// Unknown fields are preserved: only the fields the original validates are checked here.
pub fn validate_edited(value: &serde_json::Value) -> Result<(), String> {
    let collections = value
        .as_array()
        .ok_or("O documento deve ser uma lista de coleções.")?;
    let mut collection_ids = std::collections::HashSet::new();
    for (index, collection) in collections.iter().enumerate() {
        let object = collection
            .as_object()
            .ok_or_else(|| format!("Coleção {index} inválida."))?;
        let id = object
            .get("id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .trim();
        if id.is_empty() {
            return Err(format!("Coleção {index} sem identificador."));
        }
        if !collection_ids.insert(id.to_string()) {
            return Err(format!("Identificador de coleção repetido: {id}"));
        }
        let title = object
            .get("title")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .trim();
        if title.is_empty() {
            return Err(format!("Coleção {id} sem título."));
        }
        let mut folder_ids = std::collections::HashSet::new();
        let folders = object
            .get("folders")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default();
        for (folder_index, folder) in folders.iter().enumerate() {
            let folder = folder
                .as_object()
                .ok_or_else(|| format!("Pasta {folder_index} de {id} inválida."))?;
            let folder_id = folder
                .get("id")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .trim();
            if folder_id.is_empty() {
                return Err(format!("Pasta {folder_index} de {id} sem identificador."));
            }
            if !folder_ids.insert(folder_id.to_string()) {
                return Err(format!("Identificador de pasta repetido: {folder_id}"));
            }
            if folder
                .get("title")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .trim()
                .is_empty()
            {
                return Err(format!("Pasta {folder_id} sem título."));
            }
            for source in folder
                .get("sources")
                .and_then(serde_json::Value::as_array)
                .into_iter()
                .flatten()
            {
                let provider = source
                    .get("provider")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("addon")
                    .to_ascii_lowercase();
                match provider.as_str() {
                    "trakt" => {
                        let list = source
                            .get("traktListId")
                            .and_then(serde_json::Value::as_i64)
                            .unwrap_or(0);
                        if list <= 0 {
                            return Err("Fonte Trakt sem lista válida.".into());
                        }
                    }
                    "tmdb" => {
                        if source
                            .get("tmdbSourceType")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("")
                            .trim()
                            .is_empty()
                        {
                            return Err("Fonte TMDB sem tipo.".into());
                        }
                    }
                    _ => {
                        let has = ["addonId", "type", "catalogId"].iter().all(|key| {
                            source
                                .get(key)
                                .and_then(serde_json::Value::as_str)
                                .unwrap_or("")
                                .trim()
                                .len()
                                > 0
                        });
                        if !has {
                            return Err(
                                "Fonte de addon incompleta (addonId, type ou catalogId faltando)."
                                    .into(),
                            );
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- what the interface gets

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CollectionView {
    pub id: String,
    pub title: String,
    pub backdrop: Option<String>,
    pub pin_to_top: bool,
    /// `TABBED_GRID`, `ROWS` or `FOLLOW_LAYOUT`.
    pub view_mode: String,
    pub show_all_tab: bool,
    pub folders: Vec<FolderView>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FolderView {
    pub id: String,
    pub title: String,
    /// What the card shows: the GIF (when enabled) or the cover. GIF/WebP play by themselves; a
    /// video URL (`.mp4`, `.webm`) is played muted in a loop.
    pub image: Option<String>,
    /// The still cover, shown while the animated one loads or if it fails.
    pub still_image: Option<String>,
    pub emoji: Option<String>,
    /// `poster`, `landscape` or `square`.
    pub shape: String,
    pub hide_title: bool,
    pub backdrop: Option<String>,
    pub logo: Option<String>,
    pub sources: Vec<FolderSource>,
    /// TMDB/Trakt sources, or catalogs of addons that are not installed (not shown).
    pub skipped_sources: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FolderSource {
    /// `addon`, `tmdb` or `trakt` (a public Trakt list resolved in Rust).
    pub provider: String,
    /// Catalog key `<manifestId>:<type>:<catalogId>` (addon sources, as the Home rows).
    pub key: String,
    /// Stored source id of a TMDB/Trakt source (the page is asked with the collection/folder ids).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    pub genre: Option<String>,
    pub label: String,
    pub addon_name: String,
    pub content_type: String,
    pub supports_pagination: bool,
}

fn clean(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}

fn genre_of(value: &Option<String>) -> Option<String> {
    clean(value).filter(|g| !g.eq_ignore_ascii_case("none"))
}

/// Collections of the profile: the copy received from the account, else the original app's store.
pub fn stored(app: &AppStore, profile: i64) -> Value {
    if let Ok(Some(value)) = app.collections(profile) {
        return value;
    }
    super::addons::legacy_store()
        .ok()
        .and_then(|l| l.collections(profile).ok().flatten())
        .unwrap_or(Value::Array(Vec::new()))
}

/// Parses the stored array; a collection that does not parse, or has no id, is skipped (as
/// `normalizeCollections`), and repeated ids keep the first one.
fn parse(value: &Value) -> Vec<StoredCollection> {
    let mut seen = std::collections::HashSet::new();
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|v| serde_json::from_value::<StoredCollection>(v.clone()).ok())
                .filter(|c| !c.id.trim().is_empty() && seen.insert(c.id.clone()))
                .collect()
        })
        .unwrap_or_default()
}

fn find_catalog<'a>(
    catalogs: &'a [AddonCatalog],
    content_type: &str,
    catalog_id: &str,
) -> Option<&'a AddonCatalog> {
    let short = catalog_id.split(',').next().unwrap_or(catalog_id);
    catalogs
        .iter()
        .find(|c| c.id == catalog_id && c.content_type == content_type)
        .or_else(|| {
            catalogs
                .iter()
                .find(|c| c.id == short && c.content_type == content_type)
        })
}

/// `findCollectionCatalog`: a catalog of the declared addon when it still exists, else any enabled
/// addon with the same catalog. Several installed manifests can share an id (more than one
/// AIOMetadata configuration, for instance), so every manifest with that id is searched, not only
/// the first one.
pub fn resolve_catalog<'a>(
    manifests: &'a [AddonManifest],
    manifest_id: &str,
    content_type: &str,
    catalog_id: &str,
) -> Option<(&'a AddonManifest, &'a AddonCatalog)> {
    let find =
        |m: &'a AddonManifest| find_catalog(&m.catalogs, content_type, catalog_id).map(|c| (m, c));
    manifests
        .iter()
        .filter(|m| m.id == manifest_id)
        .find_map(find)
        .or_else(|| manifests.iter().find_map(find))
}

fn folder_view(
    folder: &StoredFolder,
    manifests: &[AddonManifest],
    show_catalog_type: bool,
    collection_id: &str,
    tmdb_available: bool,
    trakt_available: bool,
) -> FolderView {
    let sources = if folder.sources.is_empty() {
        &folder.catalog_sources
    } else {
        &folder.sources
    };
    let mut resolved = Vec::new();
    let mut skipped = 0;
    for source in sources {
        let provider = clean(&source.provider).unwrap_or_else(|| "addon".into());
        if provider.eq_ignore_ascii_case("tmdb") {
            let Some(source_id) = clean(&source.id) else {
                skipped += 1;
                continue;
            };
            let source_type = clean(&source.tmdb_source_type).unwrap_or_else(|| "DISCOVER".into());
            // Without a TMDB key no TMDB source is listed (as before).
            if !tmdb_available || !super::tmdb::supported(&source_type) {
                skipped += 1;
                continue;
            }
            let media_type = if source_type.eq_ignore_ascii_case("NETWORK") {
                super::tmdb::MediaType::Tv
            } else {
                super::tmdb::MediaType::parse(source.media_type.as_deref())
            };
            let name = clean(&source.title)
                .or_else(|| clean(&source.name))
                .or_else(|| clean(&source.genre))
                .unwrap_or_else(|| "TMDB".into());
            let content_type = media_type.content_type();
            // The original's TMDB tabs show the source title only (no " - Movies" suffix).
            resolved.push(FolderSource {
                provider: "tmdb".into(),
                key: format!("tmdb:{collection_id}:{}:{source_id}", folder.id),
                source_id: Some(source_id),
                genre: None,
                label: name,
                addon_name: "TMDB".into(),
                content_type: content_type.into(),
                // The original pages discover, lists, networks and companies; not a collection or a
                // person's credits.
                supports_pagination: !matches!(
                    source_type.to_uppercase().as_str(),
                    "COLLECTION" | "PERSON" | "DIRECTOR"
                ),
            });
            continue;
        }
        if provider.eq_ignore_ascii_case("trakt") {
            let Some(source_def) = trakt_source_of(source) else {
                skipped += 1;
                continue;
            };
            if !trakt_available {
                skipped += 1;
                continue;
            }
            let name = clean(&source.title)
                .or_else(|| clean(&source.name))
                .unwrap_or_else(|| "Trakt".into());
            let content_type = if source_def.media_type.eq_ignore_ascii_case("TV") {
                "series"
            } else {
                "movie"
            };
            resolved.push(FolderSource {
                provider: "trakt".into(),
                key: format!("trakt:{collection_id}:{}:{}", folder.id, source_def.key()),
                source_id: Some(source_def.key()),
                genre: None,
                label: name,
                addon_name: "Trakt".into(),
                content_type: content_type.into(),
                supports_pagination: true,
            });
            continue;
        }
        let (Some(addon_id), Some(content_type), Some(catalog_id)) = (
            clean(&source.addon_id),
            clean(&source.content_type),
            clean(&source.catalog_id),
        ) else {
            skipped += 1;
            continue;
        };
        let Some((manifest, catalog)) =
            resolve_catalog(manifests, &addon_id, &content_type, &catalog_id)
        else {
            skipped += 1;
            continue;
        };
        let genre = genre_of(&source.genre);
        // `folderCatalogTabLabel`: "<catalog> · <genre>", then " - <type>" when the type is shown.
        let name = match &genre {
            Some(g) => format!("{} · {g}", catalog.name),
            None => catalog.name.clone(),
        };
        let label = if show_catalog_type {
            format!("{name} - {}", media_type_label(&catalog.content_type))
        } else {
            name
        };
        resolved.push(FolderSource {
            provider: "addon".into(),
            key: format!("{}:{}:{}", manifest.id, catalog.content_type, catalog.id),
            source_id: None,
            genre,
            label,
            addon_name: manifest.name.clone(),
            content_type: catalog.content_type.clone(),
            supports_pagination: catalog.supports_pagination(),
        });
    }
    let cover = clean(&folder.cover_image_url);
    let gif = clean(&folder.focus_gif_url).filter(|_| folder.focus_gif_enabled);
    let shape = match folder.tile_shape.to_lowercase().as_str() {
        "landscape" | "wide" => "landscape",
        "square" => "square",
        _ => "poster",
    };
    FolderView {
        id: folder.id.clone(),
        title: folder.title.clone(),
        image: gif.clone().or_else(|| cover.clone()),
        still_image: cover,
        emoji: clean(&folder.cover_emoji),
        shape: shape.into(),
        hide_title: folder.hide_title,
        backdrop: clean(&folder.hero_backdrop_url),
        logo: clean(&folder.title_logo_url),
        sources: resolved,
        skipped_sources: skipped,
    }
}

/// The stored TMDB source behind a folder tab (`tmdb_source_page`): its kind, media type, sort and
/// discover filters, taken from the account's copy of the collections (never from the UI).
pub fn tmdb_source(
    value: &Value,
    collection_id: &str,
    folder_id: &str,
    source_id: &str,
) -> Option<super::tmdb::Source> {
    let collection = parse(value).into_iter().find(|c| c.id == collection_id)?;
    let folder = collection.folders.iter().find(|f| f.id == folder_id)?;
    let sources = if folder.sources.is_empty() {
        &folder.catalog_sources
    } else {
        &folder.sources
    };
    let source = sources
        .iter()
        .find(|s| clean(&s.id).as_deref() == Some(source_id))?;
    if !clean(&source.provider).is_some_and(|p| p.eq_ignore_ascii_case("tmdb")) {
        return None;
    }
    let source_type = clean(&source.tmdb_source_type).unwrap_or_else(|| "DISCOVER".into());
    if !super::tmdb::supported(&source_type) {
        return None;
    }
    let media_type = if source_type.eq_ignore_ascii_case("NETWORK") {
        super::tmdb::MediaType::Tv
    } else {
        super::tmdb::MediaType::parse(source.media_type.as_deref())
    };
    Some(super::tmdb::Source {
        source_type,
        media_type,
        sort_by: clean(&source.sort_by),
        tmdb_id: source.tmdb_id,
        filters: source.filters.clone().unwrap_or_default(),
    })
}

fn trakt_source_of(source: &StoredSource) -> Option<super::trakt::Source> {
    if !clean(&source.provider).is_some_and(|provider| provider.eq_ignore_ascii_case("trakt")) {
        return None;
    }
    let list_id = source.trakt_list_id.filter(|id| *id > 0)?;
    Some(super::trakt::Source {
        list_id,
        media_type: clean(&source.media_type).unwrap_or_else(|| "MOVIE".into()),
        sort_by: clean(&source.sort_by).unwrap_or_else(|| "rank".into()),
        sort_how: clean(&source.sort_how).unwrap_or_else(|| "asc".into()),
    })
}

/// The stored Trakt source behind a folder tab (`trakt_source_page`), taken from the account's copy
/// of the collections and matched by the same stable key the tab exposes to the UI.
pub fn trakt_source(
    value: &Value,
    collection_id: &str,
    folder_id: &str,
    source_id: &str,
) -> Option<super::trakt::Source> {
    let collection = parse(value).into_iter().find(|c| c.id == collection_id)?;
    let folder = collection.folders.iter().find(|f| f.id == folder_id)?;
    let sources = if folder.sources.is_empty() {
        &folder.catalog_sources
    } else {
        &folder.sources
    };
    sources.iter().find_map(|source| {
        let parsed = trakt_source_of(source)?;
        (clean(&source.id).as_deref() == Some(source_id) || parsed.key() == source_id)
            .then_some(parsed)
    })
}

/// Collections that can appear on Home (at least one folder), in the stored order.
pub fn views(
    value: &Value,
    manifests: &[AddonManifest],
    show_catalog_type: bool,
    tmdb_available: bool,
    trakt_available: bool,
) -> Vec<CollectionView> {
    parse(value)
        .into_iter()
        .filter(|c| !c.folders.is_empty())
        .map(|c| CollectionView {
            folders: c
                .folders
                .iter()
                .filter(|f| !f.id.trim().is_empty())
                .map(|f| {
                    folder_view(
                        f,
                        manifests,
                        show_catalog_type,
                        &c.id,
                        tmdb_available,
                        trakt_available,
                    )
                })
                .collect(),
            id: c.id,
            title: c.title,
            backdrop: clean(&c.backdrop_image_url),
            pin_to_top: c.pin_to_top,
            view_mode: c.view_mode.to_uppercase(),
            show_all_tab: c.show_all_tab,
        })
        .filter(|c| !c.folders.is_empty())
        .collect()
}

// ---------------------------------------------------------------- collection editor

// The stored JSON is edited in place: fields Astra does not know stay as they were, and TMDB/Trakt
// sources are kept untouched behind the addon catalogs edited here.

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EditSource {
    pub addon_id: String,
    pub content_type: String,
    pub catalog_id: String,
    pub genre: Option<String>,
    /// Display only (filled when listed).
    #[serde(default)]
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EditFolder {
    pub id: String,
    pub title: String,
    pub cover_image: Option<String>,
    pub cover_emoji: Option<String>,
    /// poster, landscape or square.
    pub tile_shape: String,
    pub hide_title: bool,
    pub sources: Vec<EditSource>,
    /// TMDB / Trakt sources kept as they are (not editable here).
    #[serde(default)]
    pub other_sources: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EditCollection {
    pub id: String,
    pub title: String,
    pub backdrop: Option<String>,
    /// TABBED_GRID or ROWS.
    pub view_mode: String,
    pub show_all_tab: bool,
    pub pin_to_top: bool,
    pub folders: Vec<EditFolder>,
}

fn is_addon_source(source: &StoredSource) -> bool {
    let provider = clean(&source.provider).unwrap_or_else(|| "addon".into());
    !(provider.eq_ignore_ascii_case("tmdb") || provider.eq_ignore_ascii_case("trakt"))
}

/// The stored collections in the editor's shape.
pub fn editable(value: &Value, manifests: &[AddonManifest]) -> Vec<EditCollection> {
    parse(value)
        .into_iter()
        .map(|c| EditCollection {
            folders: c
                .folders
                .iter()
                .map(|f| {
                    let list = if f.sources.is_empty() {
                        &f.catalog_sources
                    } else {
                        &f.sources
                    };
                    let (addon, other): (Vec<&StoredSource>, Vec<&StoredSource>) =
                        list.iter().partition(|s| is_addon_source(s));
                    EditFolder {
                        id: f.id.clone(),
                        title: f.title.clone(),
                        cover_image: clean(&f.cover_image_url),
                        cover_emoji: clean(&f.cover_emoji),
                        tile_shape: f.tile_shape.clone(),
                        hide_title: f.hide_title,
                        other_sources: other.len(),
                        sources: addon
                            .into_iter()
                            .filter_map(|s| {
                                let (addon_id, content_type, catalog_id) = (
                                    clean(&s.addon_id)?,
                                    clean(&s.content_type)?,
                                    clean(&s.catalog_id)?,
                                );
                                let label = resolve_catalog(
                                    manifests,
                                    &addon_id,
                                    &content_type,
                                    &catalog_id,
                                )
                                .map(|(m, cat)| {
                                    format!(
                                        "{} · {} ({})",
                                        cat.name,
                                        media_type_label(&cat.content_type),
                                        m.name
                                    )
                                })
                                .unwrap_or_else(|| format!("{catalog_id} ({addon_id})"));
                                Some(EditSource {
                                    addon_id,
                                    content_type,
                                    catalog_id,
                                    genre: genre_of(&s.genre),
                                    label,
                                })
                            })
                            .collect(),
                    }
                })
                .collect(),
            id: c.id,
            title: c.title,
            backdrop: clean(&c.backdrop_image_url),
            view_mode: c.view_mode,
            show_all_tab: c.show_all_tab,
            pin_to_top: c.pin_to_top,
        })
        .collect()
}

fn set(obj: &mut serde_json::Map<String, Value>, key: &str, value: Value) {
    obj.insert(key.to_string(), value);
}

fn text_or_null(v: &Option<String>) -> Value {
    v.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or(Value::Null, |s| Value::String(s.to_string()))
}

/// The stored JSON with the editor's collections, in the editor's order. Ids not in `edits` are
/// removed; new ids are added; unknown fields of the existing ones are kept.
pub fn apply(value: &Value, edits: &[EditCollection]) -> Value {
    let old: Vec<Value> = value.as_array().cloned().unwrap_or_default();
    let find = |list: &[Value], id: &str| {
        list.iter()
            .find(|v| v.get("id").and_then(Value::as_str) == Some(id))
            .cloned()
    };
    let out: Vec<Value> = edits
        .iter()
        .filter(|c| !c.id.trim().is_empty())
        .map(|c| {
            let mut obj = find(&old, &c.id).and_then(|v| v.as_object().cloned()).unwrap_or_default();
            let old_folders: Vec<Value> = obj.get("folders").and_then(Value::as_array).cloned().unwrap_or_default();
            set(&mut obj, "id", Value::String(c.id.clone()));
            set(&mut obj, "title", Value::String(c.title.trim().to_string()));
            set(&mut obj, "backdropImageUrl", text_or_null(&c.backdrop));
            set(&mut obj, "viewMode", Value::String(if c.view_mode == "ROWS" { "ROWS".into() } else { "TABBED_GRID".into() }));
            set(&mut obj, "showAllTab", Value::Bool(c.show_all_tab));
            set(&mut obj, "pinToTop", Value::Bool(c.pin_to_top));
            let folders: Vec<Value> = c
                .folders
                .iter()
                .filter(|f| !f.id.trim().is_empty())
                .map(|f| {
                    let mut fo = find(&old_folders, &f.id).and_then(|v| v.as_object().cloned()).unwrap_or_default();
                    let previous: Vec<Value> = fo
                        .get("sources")
                        .and_then(Value::as_array)
                        .filter(|a| !a.is_empty())
                        .or_else(|| fo.get("catalogSources").and_then(Value::as_array))
                        .cloned()
                        .unwrap_or_default();
                    // TMDB / Trakt sources stay, after the addon catalogs.
                    let kept: Vec<Value> = previous
                        .into_iter()
                        .filter(|v| serde_json::from_value::<StoredSource>(v.clone()).is_ok_and(|s| !is_addon_source(&s)))
                        .collect();
                    let mut sources: Vec<Value> = f
                        .sources
                        .iter()
                        .map(|s| serde_json::json!({ "provider": "addon", "addonId": s.addon_id, "type": s.content_type, "catalogId": s.catalog_id, "genre": s.genre }))
                        .collect();
                    sources.extend(kept);
                    set(&mut fo, "id", Value::String(f.id.clone()));
                    set(&mut fo, "title", Value::String(f.title.trim().to_string()));
                    set(&mut fo, "coverImageUrl", text_or_null(&f.cover_image));
                    set(&mut fo, "coverEmoji", text_or_null(&f.cover_emoji));
                    set(&mut fo, "tileShape", Value::String(match f.tile_shape.as_str() { "landscape" | "square" => f.tile_shape.clone(), _ => "poster".into() }));
                    set(&mut fo, "hideTitle", Value::Bool(f.hide_title));
                    set(&mut fo, "sources", Value::Array(sources));
                    set(&mut fo, "catalogSources", Value::Array(Vec::new()));
                    Value::Object(fo)
                })
                .collect();
            set(&mut obj, "folders", Value::Array(folders));
            Value::Object(obj)
        })
        .collect();
    Value::Array(out)
}

/// A catalog of the installed addons that a folder can use.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CatalogOption {
    pub addon_id: String,
    pub addon_name: String,
    pub content_type: String,
    pub catalog_id: String,
    pub label: String,
    pub genres: Vec<String>,
}

pub fn catalog_options(manifests: &[AddonManifest]) -> Vec<CatalogOption> {
    manifests
        .iter()
        .flat_map(|m| {
            m.catalogs
                .iter()
                .filter(|c| !c.extra.iter().any(|e| e.name == "search" && e.is_required))
                .map(move |c| CatalogOption {
                    addon_id: m.id.clone(),
                    addon_name: m.name.clone(),
                    content_type: c.content_type.clone(),
                    catalog_id: c.id.clone(),
                    label: format!("{} · {}", c.name, media_type_label(&c.content_type)),
                    genres: c
                        .extra
                        .iter()
                        .find(|e| e.name == "genre")
                        .map(|e| e.options.clone())
                        .unwrap_or_default(),
                })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_core::manifest::parse_manifest;
    use serde_json::json;

    fn manifests() -> Vec<AddonManifest> {
        vec![
            parse_manifest(
                "https://a.test/manifest.json",
                r#"{"id":"a","name":"Addon A","version":"1","resources":["catalog"],"types":["movie"],
                   "catalogs":[{"type":"movie","id":"top","name":"Top"},{"type":"series","id":"pop","name":"Popular","extra":[{"name":"genre"}]}]}"#,
            )
            .unwrap(),
            parse_manifest(
                "https://b.test/manifest.json",
                r#"{"id":"b","name":"Addon B","version":"1","resources":["catalog"],"types":["movie"],"catalogs":[{"type":"movie","id":"new","name":"New"}]}"#,
            )
            .unwrap(),
        ]
    }

    #[test]
    fn folders_resolve_addon_sources_and_skip_the_rest() {
        let stored = json!([
            {"id":"c1","title":"Estúdios","folders":[
                {"id":"f1","title":"Marvel","coverImageUrl":"https://img/marvel.jpg","focusGifUrl":"https://img/marvel.gif","tileShape":"WIDE",
                 "sources":[
                    {"provider":"addon","addonId":"a","type":"movie","catalogId":"top"},
                    {"provider":"addon","addonId":"gone","type":"movie","catalogId":"new"},
                    {"provider":"addon","addonId":"a","type":"series","catalogId":"pop,extra","genre":"Drama"},
                    {"provider":"tmdb","tmdbId":420,"title":"Marvel"},
                    {"provider":"addon","addonId":"x","type":"movie","catalogId":"missing"}]},
                {"id":"f2","title":"Sem GIF","coverImageUrl":"https://img/a.jpg","focusGifUrl":"https://img/a.gif","focusGifEnabled":false,
                 "catalogSources":[{"addonId":"b","type":"movie","catalogId":"new","genre":"None"}]}
            ]},
            {"id":"empty","title":"Vazia","folders":[]},
            {"id":"c1","title":"Repetida","folders":[{"id":"x","title":"x"}]},
            {"title":"Sem id","folders":[{"id":"y","title":"y"}]},
            "lixo"
        ]);
        let views = views(&stored, &manifests(), true, false, false);
        assert_eq!(views.len(), 1);
        let c = &views[0];
        assert_eq!(
            (c.view_mode.as_str(), c.show_all_tab, c.pin_to_top),
            ("TABBED_GRID", true, false)
        );
        let f1 = &c.folders[0];
        assert_eq!(f1.image.as_deref(), Some("https://img/marvel.gif"));
        assert_eq!(f1.still_image.as_deref(), Some("https://img/marvel.jpg"));
        assert_eq!(f1.shape, "landscape");
        let keys: Vec<_> = f1
            .sources
            .iter()
            .map(|s| (s.key.as_str(), s.label.as_str(), s.genre.as_deref()))
            .collect();
        assert_eq!(
            keys,
            vec![
                ("a:movie:top", "Top - Filmes", None),
                ("b:movie:new", "New - Filmes", None),
                ("a:series:pop", "Popular · Drama - Séries", Some("Drama"))
            ]
        );
        assert_eq!(f1.skipped_sources, 2);
        let f2 = &c.folders[1];
        assert_eq!(
            f2.image.as_deref(),
            Some("https://img/a.jpg"),
            "GIF turned off in the folder"
        );
        assert_eq!(f2.sources[0].genre, None, "\"None\" is no genre");
        assert_eq!(f2.shape, "poster");
    }

    #[test]
    fn trakt_sources_become_folder_tabs_when_a_client_id_is_configured() {
        let stored = json!([{"id":"c","title":"Lists","folders":[{"id":"f","title":"Trakt","sources":[
            {"provider":"trakt","traktListId":123456,"mediaType":"MOVIE","sortBy":"added","sortHow":"desc","title":"Criterion"}
        ]}]}]);
        validate_edited(&stored).unwrap();
        let without_key = views(&stored, &[], true, false, false);
        assert_eq!(
            without_key[0].folders[0].sources.len(),
            0,
            "no client id: no Trakt tab"
        );
        let with_key = views(&stored, &[], true, false, true);
        let source = &with_key[0].folders[0].sources[0];
        assert_eq!(source.provider, "trakt");
        assert_eq!(source.label, "Criterion");
        assert_eq!(
            source.source_id.as_deref(),
            Some("trakt_123456_movie_added_desc")
        );
        assert!(source.supports_pagination);
        let parsed = trakt_source(&stored, "c", "f", source.source_id.as_deref().unwrap()).unwrap();
        assert_eq!(parsed.list_id, 123456);
        assert_eq!(parsed.sort_by(), "added");
        assert_eq!(parsed.sort_how(), "desc");
    }

    /// TMDB sources of a folder (the Netflix tabs of "Streaming Services", the lists of Actors and
    /// Directors, the parts of Film Collections): listed when the profile has a TMDB key.
    #[test]
    fn tmdb_sources_become_folder_tabs_when_a_key_is_configured() {
        let stored = json!([{"id":"collection-1","title":"Services","folders":[{"id":"folder-1","title":"Netflix",
            "sources":[
                {"id":"src-1","provider":"tmdb","mediaType":"TV","tmdbSourceType":"DISCOVER","sortBy":"popularity.desc",
                 "name":"New Series","title":"New Series","genre":"New Series",
                 "filters":{"withoutGenres":"16,10764","watchRegion":"US","withWatchProviders":"8|1796"}},
                {"id":"src-2","provider":"tmdb","mediaType":"MOVIE","tmdbSourceType":"NETWORK","tmdbId":213,"title":"Netflix"},
                {"id":"src-3","provider":"tmdb","mediaType":"MOVIE","tmdbSourceType":"COLLECTION","tmdbId":1,"title":"Saga"},
                {"id":"src-4","provider":"tmdb","mediaType":"MOVIE","tmdbSourceType":"LIST","tmdbId":8659010,"sortBy":"vote_average.desc","title":"Top Rated"}]}]}]);
        let with_key = views(&stored, &[], true, true, false);
        let tabs: Vec<_> = with_key[0].folders[0]
            .sources
            .iter()
            .map(|s| {
                (
                    s.provider.as_str(),
                    s.label.as_str(),
                    s.content_type.as_str(),
                    s.source_id.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            tabs,
            vec![
                ("tmdb", "New Series", "series", Some("src-1")),
                ("tmdb", "Netflix", "series", Some("src-2")),
                ("tmdb", "Saga", "movie", Some("src-3")),
                ("tmdb", "Top Rated", "movie", Some("src-4")),
            ]
        );
        assert_eq!(with_key[0].folders[0].skipped_sources, 0);

        // Without a key the tabs are not listed (as before).
        assert!(
            views(&stored, &[], true, false, false)[0].folders[0]
                .sources
                .is_empty()
        );

        let source =
            tmdb_source(&stored, "collection-1", "folder-1", "src-1").expect("discover source");
        assert_eq!(source.media_type, super::super::tmdb::MediaType::Tv);
        assert_eq!(
            source.filters.with_watch_providers.as_deref(),
            Some("8|1796")
        );
        assert_eq!(source.filters.without_genres.as_deref(), Some("16,10764"));
        let network =
            tmdb_source(&stored, "collection-1", "folder-1", "src-2").expect("network source");
        assert_eq!(
            network.media_type,
            super::super::tmdb::MediaType::Tv,
            "networks are TV"
        );
        assert_eq!(network.tmdb_id, Some(213));
        let collection =
            tmdb_source(&stored, "collection-1", "folder-1", "src-3").expect("collection source");
        assert_eq!(collection.tmdb_id, Some(1));
        assert!(
            !with_key[0].folders[0].sources[2].supports_pagination,
            "a collection has no pages"
        );
        assert!(
            with_key[0].folders[0].sources[3].supports_pagination,
            "a list pages"
        );
        let list = tmdb_source(&stored, "collection-1", "folder-1", "src-4").expect("list source");
        assert_eq!(list.sort_by.as_deref(), Some("vote_average.desc"));
    }

    /// Several AIOMetadata configurations installed at once share the manifest id `aio-metadata`;
    /// a source of the second one must resolve (and load) with its own catalog.
    #[test]
    fn addons_with_the_same_manifest_id_each_resolve_their_catalogs() {
        let manifests = vec![
            parse_manifest(
                "https://one.test/manifest.json",
                r#"{"id":"aio","name":"AIO 1","version":"1","resources":["catalog"],"types":["movie"],
                    "catalogs":[{"type":"movie","id":"shared","name":"Shared"}]}"#,
            )
            .unwrap(),
            parse_manifest(
                "https://two.test/manifest.json",
                r#"{"id":"aio","name":"AIO 2","version":"1","resources":["catalog"],"types":["movie"],
                    "catalogs":[{"type":"movie","id":"shared","name":"Shared"},{"type":"movie","id":"only-two","name":"Only two"}]}"#,
            )
            .unwrap(),
        ];
        let (manifest, catalog) = resolve_catalog(&manifests, "aio", "movie", "only-two")
            .expect("found in the second addon");
        assert_eq!(
            (manifest.name.as_str(), catalog.name.as_str()),
            ("AIO 2", "Only two")
        );
        // The declared addon wins for a catalog both of them have.
        let (manifest, _) = resolve_catalog(&manifests, "aio", "movie", "shared").unwrap();
        assert_eq!(manifest.name, "AIO 1");

        let stored = json!([{"id":"c","title":"C","folders":[{"id":"f","title":"F",
            "sources":[{"provider":"addon","addonId":"aio","type":"movie","catalogId":"only-two"}]}]}]);
        let views = views(&stored, &manifests, false, false, false);
        assert_eq!(views[0].folders[0].sources.len(), 1);
        assert_eq!(views[0].folders[0].sources[0].addon_name, "AIO 2");
        assert_eq!(views[0].folders[0].skipped_sources, 0);
    }

    #[test]
    fn edited_collections_are_validated_like_the_original() {
        use serde_json::json;
        let good = json!([{ "id": "c", "title": "C", "folders": [
            { "id": "f", "title": "F", "sources": [{ "provider": "addon", "addonId": "a", "type": "movie", "catalogId": "x" }] }
        ] }]);
        assert!(validate_edited(&good).is_ok());
        let bad = json!([{ "id": "c", "title": "", "folders": [] }]);
        assert!(validate_edited(&bad).is_err());
        let bad_source = json!([{ "id": "c", "title": "C", "folders": [
            { "id": "f", "title": "F", "sources": [{ "provider": "tmdb" }] }
        ] }]);
        assert!(validate_edited(&bad_source).is_err());
    }
}
