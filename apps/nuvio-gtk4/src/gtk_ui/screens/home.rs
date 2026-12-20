//! Home screen: hero banner, continue watching and the addon catalog rows.

use crate::gtk_ui::i18n::t;
use crate::gtk_ui::components;
use crate::gtk_ui::util::run_blocking;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, Label, Orientation, PolicyType, ScrolledWindow, Spinner,
};
use nuvio_app::AppCore;
use nuvio_core::catalog::MetaPreview;
use nuvio_app::services::collections::{CollectionView, FolderView};
use nuvio_store::library::ProgressEntry;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// A catalog row whose slot exists but whose page is fetched only when it nears the viewport.
struct PendingFetch {
    slot: GtkBox,
    title: String,
    addon: String,
    key: String,
    generation: u64,
}

/// One row waiting to be built by the idle loop (building 650 folder cards in one go froze the
/// first paint of the main screen).
enum PendingRow {
    Collection(CollectionView),
    Catalog { title: String, addon: String, key: String },
}

pub struct HomeScreen {
    pub root: ScrolledWindow,
    body: GtkBox,
    generation: Rc<Cell<u64>>,
    resume_dismissed: Rc<Cell<bool>>,
    core: Arc<AppCore>,
    on_open: Rc<dyn Fn(MetaPreview)>,
    on_play: Rc<dyn Fn(MetaPreview)>,
    on_continue: Rc<dyn Fn(ProgressEntry)>,
    on_folder: Rc<dyn Fn(CollectionView, FolderView)>,
    on_see_all: Rc<dyn Fn(String, String)>,
    pending_fetches: RefCell<Vec<PendingFetch>>,
    /// True when the shown content no longer matches the store (sync, profile switch):
    /// the next visit reloads instead of reloading under the user's scroll position.
    dirty: Rc<Cell<bool>>,
}

impl HomeScreen {
    pub fn new(
        core: Arc<AppCore>,
        on_open: Rc<dyn Fn(MetaPreview)>,
        on_play: Rc<dyn Fn(MetaPreview)>,
        on_continue: Rc<dyn Fn(ProgressEntry)>,
        on_folder: Rc<dyn Fn(CollectionView, FolderView)>,
        on_see_all: Rc<dyn Fn(String, String)>,
    ) -> Rc<Self> {
        let body = GtkBox::new(Orientation::Vertical, 0);
        body.add_css_class("home-body");
        body.set_direction(crate::gtk_ui::i18n::text_direction());

        let root = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .propagate_natural_width(false)
            .child(&body)
            .build();
        root.add_css_class("home-scroll");
        root.set_direction(crate::gtk_ui::i18n::text_direction());
        root.set_hexpand(true);
        root.set_vexpand(true);

        let screen = Rc::new(Self {
            root,
            body,
            generation: Rc::new(Cell::new(0)),
            resume_dismissed: Rc::new(Cell::new(false)),
            core,
            on_open,
            on_play,
            on_continue,
            on_folder,
            on_see_all,
            pending_fetches: RefCell::new(Vec::new()),
            dirty: Rc::new(Cell::new(true)),
        });
        {
            let target = screen.clone();
            screen.root.vadjustment().connect_value_changed(move |_| {
                target.check_pending_fetches();
            });
        }
        screen
    }

    /// Reloads only when the content is stale (first visit, sync or profile change), so
    /// returning to Home never restarts a load the user is already looking at.
    pub fn ensure_loaded(self: &Rc<Self>) {
        if self.dirty.replace(false) {
            self.reload();
        }
    }

    /// Marks the shown content stale; it is rebuilt on the next visit instead of now, so a
    /// background sync cannot yank the scroll position back to the top mid-scroll.
    pub fn invalidate(&self) {
        self.dirty.set(true);
    }

    pub fn reload(self: &Rc<Self>) {
        self.dirty.set(false);
        let core = self.core.clone();
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        self.resume_dismissed.set(false);
        self.pending_fetches.borrow_mut().clear();
        clear(&self.body);

        let loading = GtkBox::new(Orientation::Vertical, 12);
        loading.add_css_class("home-loading");
        loading.set_valign(Align::Center);
        loading.set_halign(Align::Center);
        loading.set_vexpand(true);
        let spinner = Spinner::new();
        spinner.set_size_request(crate::gtk_ui::px(42), crate::gtk_ui::px(42));
        spinner.start();
        let label = Label::new(Some(&t("جارٍ تحميل الرئيسية…")));
        label.add_css_class("muted");
        loading.append(&spinner);
        loading.append(&label);
        self.body.append(&loading);

        let screen = self.clone();
        run_blocking(
            "nuvio-home-view",
            move || core.runtime.block_on(nuvio_app::api::home_view(&core)),
            move |result| {
                if screen.generation.get() != generation {
                    return;
                }
                screen.render_shell(result, generation);
            },
        );
    }

    /// Paints the local part of Home (collections, continue watching) at once and then fills every
    /// catalog row as its addon answers. The old code waited for the slowest of 24 online catalogs
    /// before showing anything, which is what made the main screen feel slow.
    fn render_shell(self: &Rc<Self>, result: Result<nuvio_app::api::HomeView, String>, generation: u64) {
        clear(&self.body);
        let view = match result {
            Ok(view) => view,
            Err(error) => {
                self.render_error(&error);
                return;
            }
        };

        // Hero slot first; it is filled when the hero catalog answers.
        let hero_slot = GtkBox::new(Orientation::Vertical, 0);
        self.body.append(&hero_slot);
        let mut hero_keys: Vec<String> = Vec::new();
        if view.hero_enabled {
            hero_keys = view
                .hero_sources
                .iter()
                .filter(|key| !key.trim().is_empty())
                .take(2)
                .cloned()
                .collect();
        }
        if hero_keys.is_empty() {
            if let Some(row) = view.rows.first() {
                hero_keys.push(row.key.clone());
            }
        }
        self.fetch_hero(hero_slot, hero_keys, generation);

        // Resume prompt (profile setting): offer the latest in-progress entry once per load.
        let show_resume = !self.resume_dismissed.get()
            && self
                .core
                .app_store
                .profile_settings(self.core.active_profile())
                .map(|settings| settings.continue_watching.show_resume_prompt_on_launch)
                .unwrap_or(false);
        if show_resume {
            if let Some(entry) = view.continue_watching.iter().find(|entry| !entry.is_completed).cloned() {
                let episode = match (entry.season_number, entry.episode_number) {
                    (Some(season), Some(episode)) => format!(" — S{season:02}E{episode:02}"),
                    _ => String::new(),
                };
                let banner = GtkBox::new(Orientation::Horizontal, 12);
                banner.add_css_class("resume-banner");
                let label = Label::new(Some(&format!("{} {}{}", t("متابعة المشاهدة؟"), entry.title, episode)));
                label.set_hexpand(true);
                label.set_xalign(crate::gtk_ui::i18n::start_align());
                label.set_halign(Align::Fill);
                let resume_btn = Button::with_label(&t("استئناف"));
                resume_btn.add_css_class("primary");
                let on_continue = self.on_continue.clone();
                let entry_resume = entry.clone();
                resume_btn.connect_clicked(move |_| on_continue(entry_resume.clone()));
                let close_btn = Button::with_label(&t("إغلاق"));
                let dismissed = self.resume_dismissed.clone();
                let banner_close = banner.clone();
                close_btn.connect_clicked(move |_| {
                    dismissed.set(true);
                    banner_close.set_visible(false);
                });
                banner.append(&label);
                banner.append(&close_btn);
                banner.append(&resume_btn);
                self.body.append(&banner);
            }
        }

        if !view.continue_watching.is_empty() {
            let cards = view
                .continue_watching
                .iter()
                .map(|entry| components::continue_card(entry, &self.on_continue))
                .collect();
            self.body
                .append(&components::section(&t("متابعة المشاهدة"), cards));
        }
        let mut pending: Vec<PendingRow> = Vec::new();
        for row in view.rows {
            if let Some(collection) = row.collection {
                pending.push(PendingRow::Collection(collection));
            } else {
                pending.push(PendingRow::Catalog {
                    title: row.title,
                    addon: row.addon_name,
                    key: row.key,
                });
            }
        }
        let index = Rc::new(Cell::new(0usize));
        let screen = self.clone();
        let body = self.body.clone();
        gtk4::glib::idle_add_local(move || {
            if screen.generation.get() != generation {
                return gtk4::glib::ControlFlow::Break;
            }
            let position = index.get();
            let Some(row) = pending.get(position) else {
                // All slots exist; fetch the ones near the viewport once layout settles.
                let screen = screen.clone();
                gtk4::glib::timeout_add_local_once(Duration::from_millis(150), move || {
                    screen.check_pending_fetches();
                });
                return gtk4::glib::ControlFlow::Break;
            };
            match row {
                PendingRow::Collection(collection) => {
                    // A row of 255 folders produced hundreds of widgets and image jobs. Covers
                    // load lazily; 24 is already several screens of horizontal scrolling.
                    let cards = collection
                        .folders
                        .iter()
                        .take(24)
                        .map(|folder| folder_card(folder, collection, &screen.on_folder))
                        .collect();
                    body.append(&components::section(&collection.title, cards));
                }
                PendingRow::Catalog { title, addon, key } => {
                    let slot = GtkBox::new(Orientation::Vertical, 0);
                    // Reserve a row's height so far-below slots sit at honest positions
                    // for the lazy-fetch viewport check.
                    slot.set_size_request(-1, crate::gtk_ui::px(270));
                    body.append(&slot);
                    screen.pending_fetches.borrow_mut().push(PendingFetch {
                        slot,
                        title: title.clone(),
                        addon: addon.clone(),
                        key: key.clone(),
                        generation,
                    });
                }
            }
            index.set(position + 1);
            gtk4::glib::ControlFlow::Continue
        });
    }

    /// Fetches catalog pages for rows whose slots are within one screenful below the
    /// visible viewport (plus a prefetch margin); called on scroll and after layout.
    fn check_pending_fetches(self: &Rc<Self>) {
        let generation = self.generation.get();
        if self.pending_fetches.borrow().is_empty() {
            return;
        }
        let vadj = self.root.vadjustment();
        let viewport_bottom = vadj.value() + vadj.page_size();
        let prefetch = viewport_bottom + crate::gtk_ui::px(700) as f64;
        let mut remaining: Vec<PendingFetch> = Vec::new();
        let mut due: Vec<PendingFetch> = Vec::new();
        for pending in self.pending_fetches.borrow_mut().drain(..) {
            if pending.generation != generation {
                continue;
            }
            let near = match pending.slot.translate_coordinates(&self.body, 0.0, 0.0) {
                // Not laid out yet: fetch rather than stall the first rows.
                None => true,
                Some((_, y)) => (y as f64) < prefetch,
            };
            if near {
                due.push(pending);
            } else {
                remaining.push(pending);
            }
        }
        *self.pending_fetches.borrow_mut() = remaining;
        for pending in due {
            self.fetch_catalog_row(pending.slot, pending.title, pending.addon, pending.key, generation);
        }
    }

    fn fetch_hero(self: &Rc<Self>, slot: GtkBox, keys: Vec<String>, generation: u64) {
        if keys.is_empty() {
            return;
        }
        let core = self.core.clone();
        let screen = self.clone();
        run_blocking(
            "nuvio-home-hero",
            move || {
                core.runtime.block_on(async {
                    let pages = futures_util::future::join_all(keys.iter().map(|key| async {
                        match tokio::time::timeout(
                            Duration::from_secs(7),
                            nuvio_app::api::catalog_page(&core, key, None, None),
                        )
                        .await
                        {
                            Ok(result) => result,
                            Err(_) => Err(t("انتهت مهلة الكتالوج")),
                        }
                    }))
                    .await;
                    let mut heroes: Vec<MetaPreview> = Vec::new();
                    for page in pages.into_iter().flatten() {
                        for item in page.items {
                            if !heroes.iter().any(|hero| hero.id == item.id) {
                                heroes.push(item);
                            }
                            if heroes.len() >= 8 {
                                break;
                            }
                        }
                        if heroes.len() >= 8 {
                            break;
                        }
                    }
                    heroes.truncate(8);
                    heroes
                })
            },
            move |heroes| {
                if screen.generation.get() != generation || heroes.is_empty() {
                    return;
                }
                let carousel =
                    components::hero_carousel(&heroes, &screen.on_open, &screen.on_play);
                slot.append(&carousel);
            },
        );
    }

    fn fetch_catalog_row(
        self: &Rc<Self>,
        slot: GtkBox,
        title: String,
        addon: String,
        key: String,
        generation: u64,
    ) {
        let core = self.core.clone();
        let screen = self.clone();
        let fetch_key = key.clone();
        run_blocking(
            "nuvio-home-row",
            move || {
                core.runtime.block_on(async {
                    match tokio::time::timeout(
                        Duration::from_secs(7),
                        nuvio_app::api::catalog_page(&core, &fetch_key, None, None),
                    )
                    .await
                    {
                        Ok(result) => result,
                        Err(_) => Err(t("انتهت مهلة الكتالوج")),
                    }
                })
            },
            move |result| {
                if screen.generation.get() != generation {
                    return;
                }
                match result {
                    Ok(page) if !page.items.is_empty() => {
                        // Home rows show the first 16 titles, then the "+" card opens the catalog.
                        let cards: Vec<Button> = page
                            .items
                            .iter()
                            .take(16)
                            .map(|item| components::meta_card(item, &screen.on_open))
                            .collect();
                        let see_all = {
                            let on_see_all = screen.on_see_all.clone();
                            let title = title.clone();
                            let key = key.clone();
                            Some(Rc::new(move || on_see_all(title.clone(), key.clone()))
                                as Rc<dyn Fn()>)
                        };
                        slot.append(&components::catalog_row(&title, &addon, cards, see_all));
                    }
                    Ok(_) => {}
                    Err(error) => eprintln!("[gtk4] home row {key}: {error}"),
                }
            },
        );
    }

    fn render_error(self: &Rc<Self>, error: &str) {
        let box_ = GtkBox::new(Orientation::Vertical, 10);
        box_.add_css_class("home-error");
        box_.set_valign(Align::Center);
        box_.set_halign(Align::Center);
        box_.set_vexpand(true);
        let title = Label::new(Some(&t("تعذّر تحميل الرئيسية")));
        title.add_css_class("screen-title");
        let message = Label::new(Some(&crate::gtk_ui::i18n::localize(error)));
        message.add_css_class("muted");
        message.set_wrap(true);
        message.set_max_width_chars(80);
        let retry = Button::with_label(&t("إعادة المحاولة"));
        retry.add_css_class("primary");
        {
            let screen = self.clone();
            retry.connect_clicked(move |_| screen.reload());
        }
        box_.append(&title);
        box_.append(&message);
        box_.append(&retry);
        self.body.append(&box_);
    }
}

fn clear(container: &GtkBox) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

fn folder_card(
    folder: &FolderView,
    collection: &CollectionView,
    on_folder: &Rc<dyn Fn(CollectionView, FolderView)>,
) -> gtk4::Button {
    let (w, h) = match folder.shape.as_str() {
        "landscape" => (crate::gtk_ui::px(270), crate::gtk_ui::px(152)),
        "square" => (crate::gtk_ui::px(170), crate::gtk_ui::px(170)),
        _ => (crate::gtk_ui::px(170), crate::gtk_ui::px(255)),
    };
    // Cover collections ship an animated GIF; play it and fall back to the still cover for the
    // `.gifv` (video) links, which GdkPixbuf cannot decode.
    let animated = folder.image.as_deref().filter(|url| {
        let lower = url.to_lowercase();
        // GIF (but not the .gifv video links) and WebP can be animated; a static WebP simply
        // falls back to its first frame in `load_artwork_async`.
        (lower.contains(".gif") && !lower.contains(".gifv")) || lower.contains(".webp")
    });
    let cover = folder.still_image.as_deref().or(folder.image.as_deref());
    // Streaming-service/network folders often have only a brand logo (`titleLogoUrl`) and no
    // cover; using it avoids the letter placeholder (the missing Netflix/Hulu artwork). Logos are
    // contained instead of cover-cropped.
    let contain = cover.is_none() && folder.logo.is_some();
    let spec = components::CardSpec {
        title: &folder.title,
        subtitle: folder.sources.first().map(|source| source.label.as_str()),
        image: cover.or(folder.logo.as_deref()),
        width: w,
        height: h,
        badge: folder.emoji.as_deref(),
        progress: None,
        animation: animated,
        contain,
        // The still is loaded first; the GIF plays only while hovered, as the web client does.
    };
    let collection = collection.clone();
    let folder = folder.clone();
    let on_folder = on_folder.clone();
    components::card(spec, false, move || on_folder(collection.clone(), folder.clone()))
}
