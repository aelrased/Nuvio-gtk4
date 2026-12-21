//! Sources window: the addons' streams for one title, grouped by addon.

use crate::gtk_ui::components;
use crate::gtk_ui::i18n::t;
use crate::gtk_ui::util::run_blocking;
use crate::gtk_ui::xtream;
use gtk4::prelude::*;
use gtk4::{
    Align, ApplicationWindow, Box as GtkBox, Button, Label, Orientation, PolicyType,
    ScrolledWindow, Spinner, Window,
};
use nuvio_app::AppCore;
use nuvio_app::services::debrid;
use nuvio_app::services::easynews;
use nuvio_app::services::knaben;
use nuvio_app::services::title_names;
use nuvio_app::services::usenet;
use nuvio_app::streams::{self, StreamEntry};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

fn push_alias(out: &mut Vec<String>, value: &str) {
    let value = value.trim();
    if !value.is_empty() && !out.iter().any(|existing| existing == value) {
        out.push(value.to_string());
    }
}

const TMDB_NAMES_WAIT: Duration = Duration::from_millis(1500);
const ELCINEMA_NAMES_WAIT: Duration = Duration::from_millis(700);

async fn wait_lookup(
    rx: &mut tokio::sync::watch::Receiver<Option<Vec<String>>>,
    wait: Duration,
) -> Vec<String> {
    if let Some(names) = rx.borrow().clone() {
        return names;
    }
    let pending = async {
        loop {
            if rx.changed().await.is_err() {
                return Vec::new();
            }
            if let Some(names) = rx.borrow().clone() {
                return names;
            }
        }
    };
    tokio::time::timeout(wait, pending).await.unwrap_or_default()
}

/// TMDB-first release aliases: original-title forms, English/Latin TMDB names, elCinema
/// fallback names, then the remaining TMDB spellings. Capped so Knaben/Easynews query slots are
/// not filled with unrelated translations.
fn merge_aliases(
    title: &str,
    original_forms: &[String],
    tmdb_names: &[String],
    el_names: &[String],
    max: usize,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |value: &str| {
        let value = value.trim();
        if value.is_empty() || value == title.trim() || out.len() >= max {
            return;
        }
        if !out.iter().any(|existing| existing == value) {
            out.push(value.to_string());
        }
    };
    for form in original_forms {
        push(form);
    }
    let latin: Vec<&str> = tmdb_names
        .iter()
        .map(String::as_str)
        .filter(|value| !title_names::contains_arabic(value))
        .collect();
    let arabic: Vec<&str> = tmdb_names
        .iter()
        .map(String::as_str)
        .filter(|value| title_names::contains_arabic(value))
        .collect();
    for value in latin.iter().take(2) {
        push(value);
    }
    for value in el_names.iter().take(2) {
        push(value);
    }
    for value in latin.iter().skip(2).take(2) {
        push(value);
    }
    for value in arabic.iter().take(1) {
        push(value);
    }
    for value in el_names.iter().skip(2) {
        push(value);
    }
    for value in arabic.iter().skip(1) {
        push(value);
    }
    out.truncate(max);
    out
}

/// Moves the ordered aliases to the front of `target` (after `title` when it is present),
/// removing any duplicate local variant first, and returns the next insertion index.
fn insert_aliases(target: &mut Vec<String>, aliases: &[String], title: &str, start: usize) -> usize {
    let mut at = start;
    for name in aliases {
        let name = name.trim();
        if name.is_empty() || name == title.trim() {
            continue;
        }
        if let Some(pos) = target.iter().position(|existing| existing.trim() == name) {
            if pos < at {
                continue;
            }
            target.remove(pos);
        }
        target.insert(at, name.to_string());
        at += 1;
    }
    at
}

pub struct StreamsDialog {
    window: Window,
    list: GtkBox,
    filters: GtkBox,
    filters_scroll: ScrolledWindow,
    groups: RefCell<Vec<streams::StreamGroup>>,
    /// Addon order of each group (streaming responses arrive out of order).
    orders: RefCell<Vec<usize>>,
    filter: RefCell<Option<String>>,
    status: Label,
    spinner: Spinner,
    core: Arc<AppCore>,
    on_pick: Rc<dyn Fn(StreamEntry)>,
    on_download: Rc<dyn Fn(StreamEntry)>,
    generation: Rc<Cell<u64>>,
    limit: Cell<usize>,
    filters_snapped: Cell<bool>,
    /// Live filter chips by filter value (`None` = "الكل"), kept so a click only restyles
    /// them in place instead of rebuilding the strip (which reset its scroll position).
    filter_chips: RefCell<Vec<(Option<String>, Button)>>,
}

impl StreamsDialog {
    pub fn new(
        parent: &ApplicationWindow,
        core: Arc<AppCore>,
        title: &str,
        on_pick: Rc<dyn Fn(StreamEntry)>,
        on_download: Rc<dyn Fn(StreamEntry)>,
    ) -> Rc<Self> {
        // The original sources modal is ~1000x780 CSS pixels. Grow it with the UI scale while
        // keeping the app visible around it; the old fixed size made the 2x content cramped.
        let parent_size = (parent.width().max(1) as f64, parent.height().max(1) as f64);
        let width = crate::gtk_ui::px(1000)
            .min((parent_size.0 * 0.92) as i32)
            .max(680);
        let height = crate::gtk_ui::px(780)
            .min((parent_size.1 * 0.88) as i32)
            .max(520);
        let window = Window::builder()
            .title(&t("المصادر"))
            .transient_for(parent)
            .modal(true)
            .default_width(width)
            .default_height(height)
            .resizable(true)
            // The original is an in-app modal, not a decorated OS window: no title bar.
            .decorated(false)
            .build();
        window.add_css_class("streams-window");

        let root = GtkBox::new(Orientation::Vertical, crate::gtk_ui::px(10));
        root.set_direction(crate::gtk_ui::i18n::text_direction());
        root.set_margin_top(crate::gtk_ui::px(16));
        root.set_margin_bottom(crate::gtk_ui::px(16));
        root.set_margin_start(crate::gtk_ui::px(20));
        root.set_margin_end(crate::gtk_ui::px(20));

        let close = Button::with_label("×");
        close.add_css_class("streams-close");
        close.set_tooltip_text(Some(&t("إغلاق")));
        close.set_halign(Align::Start);
        close.set_valign(Align::Start);

        let title_box = GtkBox::new(Orientation::Vertical, 2);
        title_box.set_hexpand(true);
        title_box.set_halign(Align::Fill);
        let heading = Label::new(Some(&t("المصادر")));
        heading.add_css_class("streams-title");
        heading.set_xalign(crate::gtk_ui::i18n::start_align());
        heading.set_halign(Align::Fill);
        let subtitle_text = if title.trim().is_empty() {
            t("اختر مصدراً للتشغيل")
        } else {
            title.to_string()
        };
        let subtitle = Label::new(Some(&subtitle_text));
        subtitle.add_css_class("streams-subtitle");
        subtitle.set_xalign(crate::gtk_ui::i18n::start_align());
        subtitle.set_halign(Align::Fill);
        subtitle.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        title_box.append(&heading);
        title_box.append(&subtitle);

        let header = GtkBox::new(Orientation::Horizontal, 10);
        header.set_direction(gtk4::TextDirection::Ltr);
        header.append(&close);
        header.append(&title_box);

        let status = Label::new(Some(&t("جارٍ البحث في الإضافات…")));
        status.add_css_class("muted");
        status.add_css_class("small");
        status.set_xalign(crate::gtk_ui::i18n::start_align());
        status.set_halign(Align::Fill);
        let spinner = Spinner::new();
        spinner.start();
        let status_row = GtkBox::new(Orientation::Horizontal, 8);
        status_row.set_direction(crate::gtk_ui::i18n::text_direction());
        status_row.append(&status);
        status_row.append(&spinner);

        // Chips scroll sideways: many addons/scrapers must not widen the modal.
        let filters = GtkBox::new(Orientation::Horizontal, 8);
        filters.set_direction(crate::gtk_ui::i18n::text_direction());
        filters.set_halign(Align::Start);
        let filters_scroll = ScrolledWindow::builder()
            // Scrollable by wheel/drag, but no bar across the chips (the web hides it).
            .hscrollbar_policy(PolicyType::External)
            .vscrollbar_policy(PolicyType::Never)
            .child(&filters)
            .height_request(crate::gtk_ui::px(48))
            .build();
        filters_scroll.add_css_class("chips-scroll");
        components::drag_to_scroll(&filters_scroll, &filters);
        // RTL: start at "الكل" (right edge) instead of the last scraper.
        filters_scroll.set_direction(crate::gtk_ui::i18n::text_direction());
        filters_scroll.set_visible(false);

        let list = GtkBox::new(Orientation::Vertical, 8);
        list.set_direction(crate::gtk_ui::i18n::text_direction());
        let scroll = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .vexpand(true)
            .child(&list)
            .build();

        root.append(&header);
        root.append(&filters_scroll);
        root.append(&status_row);
        root.append(&scroll);
        window.set_child(Some(&root));

        let dialog = Rc::new(Self {
            window: window.clone(),
            list,
            filters,
            filters_scroll: filters_scroll.clone(),
            groups: RefCell::new(Vec::new()),
            orders: RefCell::new(Vec::new()),
            filter: RefCell::new(None),
            status,
            spinner,
            core,
            on_pick,
            on_download,
            generation: Rc::new(Cell::new(0)),
            limit: Cell::new(200),
            filters_snapped: Cell::new(false),
            filter_chips: RefCell::new(Vec::new()),
        });
        {
            let window = window.clone();
            close.connect_clicked(move |_| window.close());
        }
        window.present();
        dialog
    }

    pub fn search(
        self: &Rc<Self>,
        content_type: String,
        id: String,
        title: String,
        original_title: Option<String>,
        year: Option<i32>,
        season: Option<i32>,
        episode: Option<i32>,
    ) {
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        clear(&self.list);
        self.groups.borrow_mut().clear();
        self.orders.borrow_mut().clear();
        *self.filter.borrow_mut() = None;
        self.filters_snapped.set(false);
        self.filters.set_visible(false);
        self.filters_scroll.set_visible(false);
        self.status.set_text(&t("جارٍ البحث في المصادر…"));
        self.spinner.start();
        self.spinner.set_visible(true);

        let core = self.core.clone();
        let profile = core.active_profile();
        // VyseTV's "user sources only": with it on, the built-in Knaben and Easynews groups are
        // never asked. Usenet stays, since it runs only from the user's own providers/indexers.
        let user_sources_only = core
            .app_store
            .profile_settings(profile)
            .map(|settings| settings.player.user_sources_only)
            .unwrap_or(false);
        // The built-in Knaben source needs only the title, so it works even without addons.
        let builtin_query = if user_sources_only {
            None
        } else {
            knaben::Query::from_playback(&title, &content_type, year, season, episode)
        };
        let has_addons = core
            .app_store
            .addons(profile)
            .map(|items| items.iter().any(|item| item.enabled))
            .unwrap_or(false);
        let plugins = core.plugins.view(profile);
        let has_plugins = plugins.enabled && plugins.scrapers.iter().any(|scraper| scraper.enabled);
        // Saved Xtream portals act as a built-in VOD source in the Sources window, using the
        // same credentials as Live TV. Usenet stays available too when only it is configured.
        let portals = xtream::load_portals(&core);
        let usenet_config = usenet::settings(&core.app_store, profile);
        let usenet_ready = usenet_config.enabled && !usenet_config.indexers.is_empty();
        if !has_addons && !has_plugins && builtin_query.is_none() && portals.is_empty() && !usenet_ready {
            self.spinner.stop();
            self.spinner.set_visible(false);
            self.status
                .set_text(&t("لا توجد إضافات مفعّلة. أضف إضافة من الإعدادات."));
            return;
        }
        // Stream every addon group to the window as it answers (the web client does the same);
        // waiting for the slowest scraper was what left the modal spinning for half a minute.
        let (tx, rx) = std::sync::mpsc::channel::<streams::StreamPart>();
        let rx = Rc::new(std::sync::Mutex::new(rx));
        let done = Rc::new(Cell::new(false));
        {
            let screen = self.clone();
            let rx = rx.clone();
            let done = done.clone();
            gtk4::glib::timeout_add_local(Duration::from_millis(60), move || {
                if screen.generation.get() != generation {
                    return gtk4::glib::ControlFlow::Break;
                }
                // The final answer already contains every group: drop late duplicates.
                if done.get() {
                    return gtk4::glib::ControlFlow::Break;
                }
                let mut changed = false;
                if let Ok(receiver) = rx.lock() {
                    while let Ok(part) = receiver.try_recv() {
                        changed = true;
                        screen.spinner.stop();
                        screen.spinner.set_visible(false);
                        let index = {
                            let mut orders = screen.orders.borrow_mut();
                            let index = orders.partition_point(|order| *order < part.order);
                            orders.insert(index, part.order);
                            index
                        };
                        screen.groups.borrow_mut().insert(index, part.group);
                    }
                }
                if changed {
                    screen.build_filters();
                    screen.render_groups();
                }
                gtk4::glib::ControlFlow::Continue
            });
        }
        let worker_dialog = self.clone();
        run_blocking(
            "nuvio-streams",
            move || {
                core.runtime.block_on(async {
                    // Use the manifests already cached by the addons service; re-fetching all of
                    // them here delayed the first source by tens of seconds.
                    let loaded = core
                        .addons
                        .loaded()
                        .await
                        .map_err(|error| error.to_string())?;
                    let search = core.streams.begin();
                    let addon_count = streams::target_count(&loaded.manifests, &content_type, &id);
                    // Connected debrid providers get a badge on every torrent card (Knaben
                    // included) and one card per provider, exactly like the web client.
                    let profile = core.active_profile();
                    let choices: Vec<(String, String)> =
                        debrid::available(&core.app_store, profile)
                            .into_iter()
                            .map(|active| {
                                (
                                    active.provider.code().to_string(),
                                    active.provider.id().to_string(),
                                )
                            })
                            .collect();
                    let active_code = choices.first().map(|(code, _)| code.clone());
                    // Arabic titles are usually cataloged under Latin names: each built-in
                    // search below adds the elCinema English name itself, in parallel with the
                    // addons, so a slow elCinema never delays the first source shown.
                    let knaben_query = builtin_query.clone();
                    let tx_addons = tx.clone();
                    let tx_builtin = tx.clone();
                    let tx_usenet = tx.clone();
                    let tx_easynews = tx.clone();
                    let tx_iptv = tx.clone();
                    // Resolved at most once (and concurrently with the addons) from TMDB when the
                    // playback item did not carry the original title.
                    let original_lookup = Arc::new(tokio::sync::OnceCell::<Option<String>>::new());
                    // TMDB-first alternative titles and elCinema fallback run once for the whole
                    // window; groups read the shared watch channels with short waits, so a slow
                    // source never holds up the search while its result still warms the cache.
                    let (tmdb_tx, tmdb_rx) =
                        tokio::sync::watch::channel::<Option<Vec<String>>>(None);
                    let (elcinema_tx, elcinema_rx) =
                        tokio::sync::watch::channel::<Option<Vec<String>>>(None);
                    {
                        let core = core.clone();
                        let tmdb_id = id.clone();
                        let tmdb_type = content_type.clone();
                        let tx = tmdb_tx.clone();
                        tokio::spawn(async move {
                            let names = tokio::time::timeout(
                                Duration::from_secs(4),
                                nuvio_app::services::tmdb::alternative_titles_for_search(
                                    &core.client,
                                    &core.app_store,
                                    profile,
                                    &tmdb_id,
                                    &tmdb_type,
                                ),
                            )
                            .await
                            .unwrap_or_default();
                            let _ = tx.send(Some(names));
                        });
                    }
                    {
                        let lookup_title = title.clone();
                        let tx = elcinema_tx.clone();
                        tokio::spawn(async move {
                            let names = if title_names::contains_arabic(&lookup_title) {
                                title_names::elcinema_names(&lookup_title).await
                            } else {
                                Vec::new()
                            };
                            let _ = tx.send(Some(names));
                        });
                    }
                    let addons = streams::search_in_streamed(
                        &core.addons.client,
                        &core.streams,
                        &loaded.manifests,
                        &content_type,
                        &id,
                        false,
                        active_code.as_deref(),
                        search,
                        0,
                        0,
                        move |part| {
                            let _ = tx_addons.send(part);
                        },
                    );
                    // Knaben searches while the addons are still answering and streams its group
                    // as soon as it has an answer, so it never waits for the slowest addon.
                    let builtin = async {
                        let mut query = knaben_query.clone()?;
                        let mut tmdb_rx = tmdb_rx.clone();
                        let mut elcinema_rx = elcinema_rx.clone();
                        let (original_ref, tmdb_names, el_names) = tokio::join!(
                            original_lookup.get_or_init(|| async {
                                if let Some(value) = original_title
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|value| !value.is_empty())
                                {
                                    return Some(value.to_string());
                                }
                                tokio::time::timeout(
                                    Duration::from_secs(4),
                                    nuvio_app::services::tmdb::original_title_for_search(
                                        &core.client,
                                        &core.app_store,
                                        profile,
                                        &title,
                                        &content_type,
                                        year,
                                    ),
                                )
                                .await
                                .ok()
                                .flatten()
                            }),
                            wait_lookup(&mut tmdb_rx, TMDB_NAMES_WAIT),
                            wait_lookup(&mut elcinema_rx, ELCINEMA_NAMES_WAIT)
                        );
                        let original = original_ref.clone();
                        let original_forms: Vec<String> = original
                            .as_deref()
                            .map(title_names::original_title_forms)
                            .unwrap_or_default();
                        let aliases = merge_aliases(
                            &query.title,
                            &original_forms,
                            &tmdb_names,
                            &el_names,
                            5,
                        );
                        insert_aliases(&mut query.alt_titles, &aliases, &query.title, 0);
                        let query = &query;
                        let order = addon_count;
                        let group = match knaben::search(query).await {
                            Ok(items) => streams::plugin_group(
                                &core.streams,
                                search,
                                order,
                                knaben::ADDON_NAME,
                                items,
                                active_code.as_deref(),
                            ),
                            Err(error) => streams::StreamGroup {
                                addon_name: knaben::ADDON_NAME.to_string(),
                                streams: Vec::new(),
                                error: Some(error),
                            },
                        };
                        let _ = tx_builtin.send(streams::StreamPart {
                            request_id: 0,
                            order,
                            group: group.clone(),
                        });
                        Some(group)
                    };
                    // Usenet releases from the user's Newznab indexers are searched alongside the
                    // addons, so a movie can be played straight from this same Sources window.
                    let usenet_group = async {
                        if !usenet_ready {
                            return None;
                        }
                        let mut tmdb_rx = tmdb_rx.clone();
                        let mut elcinema_rx = elcinema_rx.clone();
                        let (original_ref, tmdb_names, el_names) = tokio::join!(
                            original_lookup.get_or_init(|| async {
                                if let Some(value) = original_title
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|value| !value.is_empty())
                                {
                                    return Some(value.to_string());
                                }
                                tokio::time::timeout(
                                    Duration::from_secs(4),
                                    nuvio_app::services::tmdb::original_title_for_search(
                                        &core.client,
                                        &core.app_store,
                                        profile,
                                        &title,
                                        &content_type,
                                        year,
                                    ),
                                )
                                .await
                                .ok()
                                .flatten()
                            }),
                            wait_lookup(&mut tmdb_rx, TMDB_NAMES_WAIT),
                            wait_lookup(&mut elcinema_rx, ELCINEMA_NAMES_WAIT)
                        );
                        let original = original_ref.clone();
                        let kind = if content_type.eq_ignore_ascii_case("movie") {
                            "movie"
                        } else {
                            "tv"
                        };
                        let raw = id.split(':').next().unwrap_or("").trim();
                        let imdb = raw.starts_with("tt").then_some(raw);
                        // Every spelling of the title (the meta title, its Franco/folded forms,
                        // TMDB English/translated names and its elCinema fallback name),
                        // suffixed for the indexer.
                        let mut bases = title_names::variants(&title);
                        let original_forms: Vec<String> = original
                            .as_deref()
                            .map(title_names::original_title_forms)
                            .unwrap_or_default();
                        let aliases = merge_aliases(
                            &title,
                            &original_forms,
                            &tmdb_names,
                            &el_names,
                            6,
                        );
                        insert_aliases(&mut bases, &aliases, &title, 1);
                        let mut text_queries: Vec<String> = Vec::new();
                        for base in bases {
                            let value = if kind == "tv" {
                                match (season, episode) {
                                    (Some(season), Some(episode)) => {
                                        format!("{base} S{season:02}E{episode:02}")
                                    }
                                    _ => base,
                                }
                            } else {
                                match year {
                                    Some(year) => {
                                        let with_year = format!("{base} {year}");
                                        if !text_queries
                                            .iter()
                                            .any(|existing| existing == &with_year)
                                        {
                                            text_queries.push(with_year);
                                        }
                                        base
                                    }
                                    None => base,
                                }
                            };
                            if !text_queries.iter().any(|existing| existing == &value) {
                                text_queries.push(value);
                            }
                        }
                        let order = addon_count + 1;
                        let releases = match usenet::search(
                            &core.client,
                            &usenet_config,
                            kind,
                            imdb,
                            None,
                            season.map(i64::from),
                            episode.map(i64::from),
                            &text_queries,
                        )
                        .await
                        {
                            Ok(found) => found,
                            Err(error) => {
                                let group = streams::StreamGroup {
                                    addon_name: usenet::ADDON_NAME.to_string(),
                                    streams: Vec::new(),
                                    error: Some(error),
                                };
                                let _ = tx_usenet.send(streams::StreamPart {
                                    request_id: 0,
                                    order,
                                    group: group.clone(),
                                });
                                return Some(group);
                            }
                        };
                        let items: Vec<_> = releases.iter().map(usenet::stream_of).collect();
                        let group = streams::plugin_group(
                            &core.streams,
                            search,
                            order,
                            usenet::ADDON_NAME,
                            items,
                            None,
                        );
                        let _ = tx_usenet.send(streams::StreamPart {
                            request_id: 0,
                            order,
                            group: group.clone(),
                        });
                        Some(group)
                    };
                    let easynews_settings =
                        easynews::settings(&core.app_store, core.active_profile());
                    let easynews_ready = easynews_settings.usable() && !user_sources_only;
                    let easynews_query = knaben_query.as_ref().map(|query| easynews::Query {
                        title: query.title.clone(),
                        alt_titles: query.alt_titles.clone(),
                        series: query.series,
                        year: query.year,
                        season: query.season,
                        episode: query.episode,
                    });
                    let easynews_group = async {
                        let mut query = if easynews_ready {
                            easynews_query.clone()
                        } else {
                            None
                        }?;
                        let mut tmdb_rx = tmdb_rx.clone();
                        let mut elcinema_rx = elcinema_rx.clone();
                        let (original_ref, tmdb_names, el_names) = tokio::join!(
                            original_lookup.get_or_init(|| async {
                                if let Some(value) = original_title
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|value| !value.is_empty())
                                {
                                    return Some(value.to_string());
                                }
                                tokio::time::timeout(
                                    Duration::from_secs(4),
                                    nuvio_app::services::tmdb::original_title_for_search(
                                        &core.client,
                                        &core.app_store,
                                        profile,
                                        &title,
                                        &content_type,
                                        year,
                                    ),
                                )
                                .await
                                .ok()
                                .flatten()
                            }),
                            wait_lookup(&mut tmdb_rx, TMDB_NAMES_WAIT),
                            wait_lookup(&mut elcinema_rx, ELCINEMA_NAMES_WAIT)
                        );
                        let original = original_ref.clone();
                        let original_forms: Vec<String> = original
                            .as_deref()
                            .map(title_names::original_title_forms)
                            .unwrap_or_default();
                        let aliases = merge_aliases(
                            &query.title,
                            &original_forms,
                            &tmdb_names,
                            &el_names,
                            5,
                        );
                        insert_aliases(&mut query.alt_titles, &aliases, &query.title, 0);
                        let query = &query;
                        let order = addon_count + 2;
                        let hits =
                            match easynews::search(&core.client, &easynews_settings, query).await {
                                Ok(found) => found,
                                Err(error) => {
                                    let group = streams::StreamGroup {
                                        addon_name: easynews::ADDON_NAME.to_string(),
                                        streams: Vec::new(),
                                        error: Some(error),
                                    };
                                    let _ = tx_easynews.send(streams::StreamPart {
                                        request_id: 0,
                                        order,
                                        group: group.clone(),
                                    });
                                    return Some(group);
                                }
                            };
                        let items: Vec<_> = hits.iter().map(easynews::stream_of).collect();
                        let group = streams::plugin_group(
                            &core.streams,
                            search,
                            order,
                            easynews::ADDON_NAME,
                            items,
                            None,
                        );
                        let _ = tx_easynews.send(streams::StreamPart {
                            request_id: 0,
                            order,
                            group: group.clone(),
                        });
                        Some(group)
                    };
                    // Saved Xtream portals: search their movie/series catalog with every known
                    // spelling of the title (localized, original, English/French, Franco) and
                    // present the matching streams as an ordinary IPTV group in this window.
                    let iptv_group = async {
                        if portals.is_empty() {
                            return None;
                        }
                        let original = original_lookup
                            .get_or_init(|| async {
                                if let Some(value) = original_title
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|value| !value.is_empty())
                                {
                                    return Some(value.to_string());
                                }
                                tokio::time::timeout(
                                    Duration::from_secs(4),
                                    nuvio_app::services::tmdb::original_title_for_search(
                                        &core.client,
                                        &core.app_store,
                                        profile,
                                        &title,
                                        &content_type,
                                        year,
                                    ),
                                )
                                .await
                                .ok()
                                .flatten()
                            })
                            .await
                            .clone();
                        let mut tmdb_rx = tmdb_rx.clone();
                        let mut elcinema_rx = elcinema_rx.clone();
                        let (tmdb_names, el_title, el_original) = tokio::join!(
                            wait_lookup(&mut tmdb_rx, TMDB_NAMES_WAIT),
                            wait_lookup(&mut elcinema_rx, ELCINEMA_NAMES_WAIT),
                            async {
                                match original.as_deref() {
                                    Some(value) if title_names::contains_arabic(value) => {
                                        title_names::elcinema_names(value).await
                                    }
                                    _ => Vec::new(),
                                }
                            }
                        );
                        let mut aliases = Vec::new();
                        for value in title_names::variants(&title) {
                            push_alias(&mut aliases, &value);
                        }
                        if let Some(original) = &original {
                            for value in title_names::variants(original) {
                                push_alias(&mut aliases, &value);
                            }
                            for value in title_names::original_title_forms(original) {
                                push_alias(&mut aliases, &value);
                            }
                        }
                        for value in tmdb_names
                            .into_iter()
                            .chain(el_title)
                            .chain(el_original)
                        {
                            push_alias(&mut aliases, &value);
                        }
                        let order = addon_count + 3;
                        let items = match xtream::search_vod(
                            &core.client,
                            &portals,
                            &content_type,
                            &aliases,
                            year,
                            season,
                            episode,
                        )
                        .await
                        {
                            Ok(items) => items,
                            Err(error) => {
                                let group = streams::StreamGroup {
                                    addon_name: xtream::VOD_ADDON_NAME.to_string(),
                                    streams: Vec::new(),
                                    error: Some(error),
                                };
                                let _ = tx_iptv.send(streams::StreamPart {
                                    request_id: 0,
                                    order,
                                    group: group.clone(),
                                });
                                return Some(group);
                            }
                        };
                        let group = streams::plugin_group(
                            &core.streams,
                            search,
                            order,
                            xtream::VOD_ADDON_NAME,
                            items,
                            None,
                        );
                        let _ = tx_iptv.send(streams::StreamPart {
                            request_id: 0,
                            order,
                            group: group.clone(),
                        });
                        Some(group)
                    };
                    let (mut groups, builtin, usenet_result, easynews_result, iptv_result) =
                        tokio::join!(addons, builtin, usenet_group, easynews_group, iptv_group);
                    if let Some(group) = builtin {
                        groups.push(group);
                    }
                    if let Some(group) = usenet_result {
                        groups.push(group);
                    }
                    if let Some(group) = easynews_result {
                        groups.push(group);
                    }
                    if let Some(group) = iptv_result {
                        groups.push(group);
                    }
                    streams::duplicate_for_providers(&core.streams, &mut groups, &choices);
                    Ok::<Vec<streams::StreamGroup>, String>(groups)
                })
            },
            move |result| {
                done.set(true);
                if worker_dialog.generation.get() != generation {
                    return;
                }
                worker_dialog.spinner.stop();
                worker_dialog.spinner.set_visible(false);
                match result {
                    Ok(groups) => worker_dialog.render(groups),
                    Err(error) => worker_dialog.status.set_text(&crate::gtk_ui::i18n::t_fmt(
                        "تعذّر البحث: {}",
                        &[format!("{}", error)],
                    )),
                }
            },
        );
    }

    fn render(self: &Rc<Self>, groups: Vec<streams::StreamGroup>) {
        *self.orders.borrow_mut() = (0..groups.len()).collect();
        *self.groups.borrow_mut() = groups;
        *self.filter.borrow_mut() = None;
        self.limit.set(200);
        self.build_filters();
        self.render_groups();
    }

    /// Restyles the existing chips for the current filter without touching the strip, so
    /// its horizontal scroll position (and the selected addon on screen) survives a click.
    fn refresh_filter_chips(&self) {
        let current = self.filter.borrow().clone();
        for (name, chip) in self.filter_chips.borrow().iter() {
            let active = match (&current, name) {
                (None, None) => true,
                (Some(selected), Some(chip_name)) => selected == chip_name,
                _ => false,
            };
            if active {
                chip.add_css_class("active");
            } else {
                chip.remove_css_class("active");
            }
        }
    }

    /// Addon chips above the sources (web `.source-filters`).
    fn build_filters(self: &Rc<Self>) {
        // Rebuilding drops every chip, which resets the strip's adjustment to the start:
        // remember where the user scrolled to and restore it once the range is final
        // again (a later groups update must not lose the addon they scrolled to).
        let restore_value = self.filters_scroll.hadjustment().value();
        clear(&self.filters);
        self.filter_chips.borrow_mut().clear();
        let groups = self.groups.borrow().clone();
        if groups.len() <= 1 {
            self.filters.set_visible(false);
            self.filters_scroll.set_visible(false);
            return;
        }
        self.filters.set_visible(true);
        self.filters_scroll.set_visible(true);
        let current = self.filter.borrow().clone();
        // The web chips show the addon name only (the count is in the status line).
        let all = Button::with_label(&t("الكل"));
        all.add_css_class("chip");
        if current.is_none() {
            all.add_css_class("active");
        }
        {
            let screen = self.clone();
            all.connect_clicked(move |_| {
                *screen.filter.borrow_mut() = None;
                screen.refresh_filter_chips();
                screen.render_groups();
            });
        }
        self.filters.append(&all);
        self.filter_chips.borrow_mut().push((None, all.clone()));
        for group in groups.iter() {
            if group.streams.is_empty() && group.error.is_none() {
                continue;
            }
            let chip = Button::with_label(&group.addon_name);
            chip.add_css_class("chip");
            if current.as_deref() == Some(group.addon_name.as_str()) {
                chip.add_css_class("active");
            }
            {
                let screen = self.clone();
                let name = group.addon_name.clone();
                chip.connect_clicked(move |_| {
                    *screen.filter.borrow_mut() = Some(name.clone());
                    screen.refresh_filter_chips();
                    screen.render_groups();
                });
            }
            self.filters.append(&chip);
            self.filter_chips
                .borrow_mut()
                .push((Some(group.addon_name.clone()), chip.clone()));
        }
        // Once per search, snap to the start chip (الكل); on later rebuilds (streaming
        // groups arriving) restore the position the user had scrolled to instead. The
        // adjustment only has its final range after the first allocation, so retry briefly.
        if self.filters_snapped.replace(true) {
            let scroll = self.filters_scroll.clone();
            let mut ticks = 0u32;
            gtk4::glib::timeout_add_local(Duration::from_millis(50), move || {
                ticks += 1;
                let adjustment = scroll.hadjustment();
                if adjustment.upper() > adjustment.page_size() {
                    let max = adjustment.upper() - adjustment.page_size();
                    adjustment.set_value(
                        restore_value.clamp(adjustment.lower(), max.max(adjustment.lower())),
                    );
                    if restore_value <= max {
                        return gtk4::glib::ControlFlow::Break;
                    }
                }
                if ticks >= 20 {
                    gtk4::glib::ControlFlow::Break
                } else {
                    gtk4::glib::ControlFlow::Continue
                }
            });
            return;
        }
        let scroll = self.filters_scroll.clone();
        let rtl = crate::gtk_ui::i18n::text_direction() == gtk4::TextDirection::Rtl;
        let mut ticks = 0u32;
        gtk4::glib::timeout_add_local(Duration::from_millis(50), move || {
            ticks += 1;
            let adjustment = scroll.hadjustment();
            // Keep snapping for ~1 s: the strip's final width is only known after every chip is
            // measured, and the first estimate left the active "الكل" off-screen.
            // Start edge: maximum in RTL, minimum in LTR.
            if adjustment.upper() > adjustment.page_size() {
                adjustment.set_value(if rtl {
                    adjustment.upper() - adjustment.page_size()
                } else {
                    adjustment.lower()
                });
            }
            if ticks >= 20 {
                gtk4::glib::ControlFlow::Break
            } else {
                gtk4::glib::ControlFlow::Continue
            }
        });
    }

    fn render_groups(self: &Rc<Self>) {
        clear(&self.list);
        let filter = self.filter.borrow().clone();
        let groups = self.groups.borrow().clone();
        let total: usize = groups
            .iter()
            .filter(|group| {
                filter
                    .as_deref()
                    .map_or(true, |name| name == group.addon_name)
            })
            .map(|group| group.streams.len())
            .sum();
        let limit = self.limit.get();
        let mut rendered = 0usize;
        let mut more = false;
        for group in groups {
            if filter
                .as_deref()
                .is_some_and(|name| name != group.addon_name.as_str())
            {
                continue;
            }
            if group.streams.is_empty() && group.error.is_none() {
                continue;
            }
            if let Some(error) = group.error {
                let label = Label::new(Some(&crate::gtk_ui::i18n::localize(&error)));
                label.add_css_class("error-text");
                label.set_xalign(crate::gtk_ui::i18n::start_align());
                label.set_halign(Align::Fill);
                self.list.append(&label);
            }
            for entry in group.streams {
                if rendered >= limit {
                    more = true;
                    break;
                }
                self.list.append(&self.row(entry));
                rendered += 1;
            }
            if more {
                break;
            }
        }
        if more {
            let button = Button::with_label(&crate::gtk_ui::i18n::t_fmt(
                "عرض المزيد من المصادر ({})",
                &[format!("{}", total.saturating_sub(rendered))],
            ));
            button.add_css_class("secondary");
            button.set_halign(Align::Center);
            button.set_margin_top(10);
            button.set_margin_bottom(16);
            {
                let screen = self.clone();
                button.connect_clicked(move |_| {
                    screen.limit.set(screen.limit.get() + 300);
                    screen.render_groups();
                });
            }
            self.list.append(&button);
        }
        if total == 0 {
            self.status
                .set_text(&t("لا توجد مصادر. تأكد من وجود إضافة مصارف مفعّلة."));
        } else if total > rendered {
            self.status.set_text(&crate::gtk_ui::i18n::t_fmt(
                "{} مصدراً · يُعرض {}",
                &[format!("{}", total), format!("{}", rendered)],
            ));
        } else {
            self.status.set_text(&crate::gtk_ui::i18n::t_fmt(
                "{} مصدراً",
                &[format!("{}", total)],
            ));
        }
    }

    fn row(self: &Rc<Self>, entry: StreamEntry) -> GtkBox {
        let button = Button::new();
        button.add_css_class("stream-row");
        button.set_halign(Align::Fill);
        let column = GtkBox::new(Orientation::Vertical, 5);
        column.set_direction(gtk4::TextDirection::Ltr);

        let cleaned = |value: &Option<String>| {
            value
                .as_deref()
                .map(str::trim)
                .filter(|text| !text.is_empty() && !text.eq_ignore_ascii_case("unknown"))
                .map(str::to_string)
        };
        // The original shows the torrent/file name when the addon has one: it carries the
        // release tags the badge rules read. "Unknown" placeholders are skipped.
        let name = cleaned(&entry.filename)
            .or_else(|| cleaned(&entry.title))
            .or_else(|| cleaned(&entry.name))
            .unwrap_or_else(|| t("مصدر"));
        // The badge rules run on the torrent/file name first, then the description.
        let haystack = format!(
            "{} {} {}",
            name,
            entry.filename.clone().unwrap_or_default(),
            entry.description.clone().unwrap_or_default()
        );
        let upper = haystack.to_uppercase();
        let name = display_name(&entry, &name);
        let resolution = resolution_of(&upper);
        let hdr = hdr_of(&upper);

        let title = Label::new(Some(&name));
        title.add_css_class("stream-name");
        title.set_direction(gtk4::TextDirection::Ltr);
        title.set_xalign(0.0);
        title.set_halign(Align::Fill);
        title.set_hexpand(true);
        title.set_wrap(true);
        title.set_max_width_chars(78);
        title.set_ellipsize(gtk4::pango::EllipsizeMode::End);

        let source = GtkBox::new(Orientation::Vertical, 1);
        source.set_halign(Align::End);
        source.set_valign(Align::Start);
        let addon = Label::new(Some(&entry.addon_name));
        addon.add_css_class("stream-source");
        addon.set_xalign(1.0); // inside the LTR technical column: end-aligned on purpose
        addon.set_halign(Align::End);
        source.append(&addon);

        let quality_row = GtkBox::new(Orientation::Horizontal, 6);
        quality_row.set_direction(gtk4::TextDirection::Ltr);
        quality_row.set_halign(Align::End);
        let quality_text = if hdr.is_empty() {
            resolution.clone()
        } else {
            format!("{resolution} {hdr}")
        };
        let quality = Label::new(Some(&quality_text));
        quality.add_css_class("stream-quality");
        quality_row.append(&quality);
        if let Some(provider) = provider_badge(&entry, &upper) {
            let badge = Label::new(Some(&provider));
            badge.add_css_class("provider-badge");
            quality_row.append(&badge);
        }
        source.append(&quality_row);

        let top = GtkBox::new(Orientation::Horizontal, 12);
        top.set_direction(gtk4::TextDirection::Ltr);
        top.append(&title);
        top.append(&source);
        column.append(&top);

        let meta_row = GtkBox::new(Orientation::Horizontal, 8);
        meta_row.set_direction(gtk4::TextDirection::Ltr);
        let mut meta = Vec::new();
        if let Some(seeders) = seeders_of(&haystack) {
            meta.push(format!("👤 {seeders}"));
        }
        if let Some(size) = entry.video_size {
            meta.push(format!("💾 {}", format_size(size)));
        } else if let Some(size) = size_of(&haystack) {
            meta.push(format!("💾 {size}"));
        }
        meta.push(match entry.kind {
            streams::StreamKind::Torrent => "🧲 EXT".into(),
            streams::StreamKind::Debrid => "⚡ EXT".into(),
            streams::StreamKind::YouTube => "▶ YouTube".into(),
            streams::StreamKind::External => "↗ EXT".into(),
            streams::StreamKind::Direct => "▶".into(),
            streams::StreamKind::Usenet => "📦 NZB".into(),
            streams::StreamKind::Easynews => "📦 EZ".into(),
        });
        if !entry.header_names.is_empty() {
            meta.push("🔑".into());
        }
        let meta_label = Label::new(Some(&meta.join("  ·  ")));
        meta_label.add_css_class("stream-meta");
        meta_label.set_xalign(0.0);
        meta_label.set_halign(Align::Start);
        meta_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        meta_row.append(&meta_label);

        let flags = flags_of(&haystack);
        if !flags.is_empty() {
            let flag_label = Label::new(Some(&flags));
            flag_label.add_css_class("stream-flags");
            flag_label.set_xalign(0.0);
            flag_label.set_margin_start(4);
            meta_row.append(&flag_label);
        }

        let spacer = GtkBox::new(Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        meta_row.append(&spacer);
        column.append(&meta_row);

        // Badges parsed from the torrent/file name, as the original's stream-badges row.
        let badges = GtkBox::new(Orientation::Horizontal, 5);
        badges.set_direction(gtk4::TextDirection::Ltr);
        badges.set_halign(Align::Start);
        let mut seen: Vec<&str> = Vec::new();
        for (needle, label, css) in badge_rules() {
            if upper.contains(needle) && !seen.contains(&label) {
                seen.push(label);
                let badge = Label::new(Some(label));
                badge.add_css_class("stream-badge");
                badge.add_css_class(css);
                badge.set_halign(Align::Start);
                badges.append(&badge);
            }
        }
        column.append(&badges);

        button.set_child(Some(&column));
        button.set_hexpand(true);
        let on_pick = self.on_pick.clone();
        let window = self.window.clone();
        let entry_download = entry.clone();
        // Every kind that resolves to one file can be downloaded (direct, debrid-resolved,
        // torrent through the P2P engine, Usenet/Easynews relays) — like the original's
        // stream actions menu, which offers Download on every source. External/YouTube
        // have no single file to save here.
        let downloadable = matches!(
            entry.kind,
            streams::StreamKind::Direct
                | streams::StreamKind::Debrid
                | streams::StreamKind::Torrent
                | streams::StreamKind::Usenet
                | streams::StreamKind::Easynews
        );
        button.connect_clicked(move |_| {
            window.close();
            on_pick(entry.clone());
        });
        let wrapper = GtkBox::new(Orientation::Horizontal, 6);
        wrapper.append(&button);
        if downloadable {
            let download = Button::from_icon_name("document-save-symbolic");
            download.add_css_class("stream-download");
            download.set_tooltip_text(Some(&t("تنزيل")));
            download.set_valign(Align::Start);
            let on_download = self.on_download.clone();
            download.connect_clicked(move |_| on_download(entry_download.clone()));
            wrapper.append(&download);
        }
        wrapper
    }
}

/// A short "480P (web)" or "Unknown" stream name is replaced with the title the scraper put in
/// the description (`✎ Cold Pursuit (2019)`), as the original sources list does.
fn display_name(entry: &StreamEntry, name: &str) -> String {
    let upper = name.to_uppercase();
    let generic = upper.contains("UNKNOWN")
        || (name.chars().count() < 30
            && ["480P", "720P", "1080P", "FHD", "4K", "UHD", " WEB", " HD "]
                .iter()
                .any(|marker| upper.contains(marker)));
    if generic {
        if let Some(line) = entry
            .description
            .as_deref()
            .and_then(|text| text.lines().find(|line| line.contains('✎')))
        {
            let title: String = line
                .trim()
                .trim_start_matches(|c: char| {
                    c.is_whitespace()
                        || c == '\u{200e}'
                        || c == '\u{200f}'
                        || c == '✎'
                        || c == '\u{fe0e}'
                })
                .trim()
                .to_string();
            if !title.is_empty() {
                return title;
            }
        }
    }
    name.to_string()
}

fn badge_rules() -> Vec<(&'static str, &'static str, &'static str)> {
    vec![
        ("2160P", "4K", "badge-violet"),
        ("4K", "4K", "badge-violet"),
        ("UHD", "UHD", "badge-gray"),
        ("1080P", "1080p", "badge-blue"),
        ("FHD", "FHD", "badge-gray"),
        ("720P", "720p", "badge-gray"),
        ("HDR10+", "HDR10+", "badge-orange"),
        ("HDR10", "HDR10", "badge-orange"),
        ("DOLBYVISION", "DV", "badge-violet"),
        ("DOVI", "DV", "badge-violet"),
        ("HDR", "HDR", "badge-orange"),
        ("HEVC", "HEVC", "badge-cyan"),
        ("H.265", "H.265", "badge-cyan"),
        ("H265", "H.265", "badge-cyan"),
        ("X265", "H.265", "badge-cyan"),
        ("AVC", "AVC", "badge-cyan"),
        ("H.264", "H.264", "badge-cyan"),
        ("H264", "H.264", "badge-cyan"),
        ("10BIT", "10-BIT", "badge-violet"),
        ("10-BIT", "10-BIT", "badge-violet"),
        ("WEB-DL", "WEB-DL", "badge-cyan"),
        ("WEBRIP", "WEBRip", "badge-blue"),
        ("BLURAY", "BluRay", "badge-blue"),
        ("BDRIP", "BDRip", "badge-blue"),
        ("REMUX", "REMUX", "badge-violet"),
        ("ATMOS", "ATMOS", "badge-green"),
        ("DDP", "DDP", "badge-green"),
        ("AAC", "AAC", "badge-green"),
        ("5.1", "5.1", "badge-green"),
        ("7.1", "7.1", "badge-green"),
        ("SURROUND", "SURROUND", "badge-gray"),
        ("MKV", "MKV", "badge-gray"),
        ("MP4", "MP4", "badge-gray"),
        ("EXTENDED", "EXTENDED", "badge-gray"),
        ("NETFLIX", "NETFLIX", "badge-red"),
        ("DUBBED", "DUBBED", "badge-blue"),
        ("DIGITAL", "DIGITAL", "badge-gray"),
        ("MULTI", "MULTI", "badge-gray"),
        ("CUT", "cut", "badge-gray"),
    ]
}

fn resolution_of(upper: &str) -> String {
    if upper.contains("2160P") || upper.contains("4K") || upper.contains("UHD") {
        "4K".into()
    } else if upper.contains("1080P") {
        "1080p".into()
    } else if upper.contains("720P") {
        "720p".into()
    } else if upper.contains("480P") {
        "480p".into()
    } else {
        "HD".into()
    }
}

fn hdr_of(upper: &str) -> &'static str {
    if upper.contains("DOLBYVISION") || upper.contains("DOVI") {
        "DV"
    } else if upper.contains("HDR10+") {
        "HDR10+"
    } else if upper.contains("HDR10") {
        "HDR10"
    } else if upper.contains("HDR") {
        "HDR"
    } else {
        ""
    }
}

fn provider_badge(entry: &StreamEntry, haystack: &str) -> Option<String> {
    // Addons print their debrid/direct marker in the name ("🛰 TB", "RD", "TorBox") even when
    // playback goes through their own resolver, so read the marker as the original does.
    let mut provider = entry
        .debrid_provider
        .as_deref()
        .unwrap_or("")
        .to_lowercase();
    for marker in [
        "torbox",
        "real-debrid",
        "real debrid",
        "alldebrid",
        "premiumize",
        "debrid-link",
    ] {
        if haystack.contains(&marker.to_uppercase()) {
            provider = marker.to_string();
            break;
        }
    }
    if provider.is_empty() {
        // StremioLabAR / Torrentio print "🛰️TB" (or "🛰RD") at the end of the short name.
        let marker = entry.name.as_deref().unwrap_or("").to_uppercase();
        let marker = marker.trim_matches(|c: char| c == '\u{200e}' || c == '\u{200f}');
        if marker.contains("TB") || haystack.contains("TORBOX") {
            provider = "tb".into();
        } else if marker.contains("RD")
            || haystack.contains("REAL-DEBRID")
            || haystack.contains("REALDEBRID")
        {
            provider = "rd".into();
        } else if marker.contains("AD") && marker.contains("🛰") {
            provider = "ad".into();
        } else if marker.contains("PM") && marker.contains("🛰") {
            provider = "pm".into();
        }
    }
    let short = if provider == "tb" || provider.contains("torbox") {
        "TB"
    } else if provider == "rd" || provider.contains("real") {
        "RD"
    } else if provider == "ad" || provider.contains("alldebrid") {
        "AD"
    } else if provider == "pm" || provider.contains("premiumize") {
        "PM"
    } else if provider.contains("debrid-link") || provider.contains("debridlink") {
        "DL"
    } else if entry.debrid_provider.is_some() {
        "DB"
    } else {
        return None;
    };
    Some(short.to_string())
}

/// `👤 36` / `👥 707` / `Seeders: 53` from the torrent name or description.
fn seeders_of(text: &str) -> Option<u32> {
    for marker in ["👤", "👥", "👨‍👩‍👦", "SEEDERS:", "SEEDERS"] {
        if let Some(index) = text.find(marker) {
            let rest = &text[index + marker.len()..];
            let digits: String = rest
                .chars()
                .skip_while(|c| c.is_whitespace() || *c == ':')
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(value) = digits.parse::<u32>() {
                if value > 0 {
                    return Some(value);
                }
            }
        }
    }
    None
}

/// `💾 16.39 GB` fallback when the addon did not send `videoSize`.
fn size_of(text: &str) -> Option<String> {
    let index = text.find('💾')?;
    let rest = &text[index + '💾'.len_utf8()..];
    let tokens: Vec<&str> = rest.split_whitespace().take(3).collect();
    if tokens.is_empty() {
        return None;
    }
    let number = tokens[0].trim();
    let mut value = number.to_string();
    if let Some(unit) = tokens.get(1).filter(|unit| {
        let upper = unit.to_uppercase();
        upper.starts_with("GB") || upper.starts_with("MB") || upper.starts_with("TB")
    }) {
        value = format!("{number} {}", unit.to_uppercase());
    }
    let lower = value.to_lowercase();
    if lower.contains("gb") || lower.contains("mb") || lower.contains("tb") {
        Some(value)
    } else {
        None
    }
}

/// Flag emojis (regional indicator pairs) already present in the source text.
fn flags_of(text: &str) -> String {
    let mut flags: Vec<String> = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0;
    while index + 1 < chars.len() {
        let first = chars[index] as u32;
        let second = chars[index + 1] as u32;
        if (0x1F1E6..=0x1F1FF).contains(&first) && (0x1F1E6..=0x1F1FF).contains(&second) {
            let flag: String = [chars[index], chars[index + 1]].iter().collect();
            if !flags.contains(&flag) {
                flags.push(flag);
            }
            index += 2;
        } else {
            index += 1;
        }
    }
    flags.join(" ")
}

fn format_size(bytes: i64) -> String {
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    let value = bytes as f64;
    if value >= GB {
        format!("{:.2} GB", value / GB)
    } else {
        format!("{:.0} MB", value / MB)
    }
}

fn clear(container: &GtkBox) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tmdb_first_aliases_put_english_before_elcinema_and_local_variants() {
        let tmdb = vec![
            "The Blue Elephant".to_string(),
            "El Feel El Azraq".to_string(),
            "Le Bleu de l'Éléphant".to_string(),
            "الفيل الأزرق".to_string(),
        ];
        let el = vec!["El Feel El Azraq".to_string(), "The Blue Elephant".to_string()];
        let original = vec!["الفيل الأزرق".to_string()];
        let aliases = merge_aliases("الفيل الأزرق", &original, &tmdb, &el, 5);
        assert_eq!(
            aliases,
            vec![
                "The Blue Elephant".to_string(),
                "El Feel El Azraq".to_string(),
                "Le Bleu de l'Éléphant".to_string()
            ]
        );
        assert_eq!(aliases.len(), 3);
    }

    #[test]
    fn merging_into_alt_titles_moves_matching_local_variants_to_the_front() {
        let mut target = vec![
            "الفيل الازرق".to_string(),
            "Al Feel alazrq".to_string(),
        ];
        let aliases = vec!["The Blue Elephant".to_string(), "الفيل الازرق".to_string()];
        insert_aliases(&mut target, &aliases, "الفيل الأزرق", 0);
        assert_eq!(
            target,
            vec![
                "The Blue Elephant".to_string(),
                "الفيل الازرق".to_string(),
                "Al Feel alazrq".to_string()
            ]
        );
    }
}
