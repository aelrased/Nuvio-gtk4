//! Library screen: saved titles, continue watching and history of the active profile.

use crate::gtk_ui::artwork::ArtworkWidget;
use crate::gtk_ui::i18n::t;
use crate::gtk_ui::components;
use crate::gtk_ui::image_loader;
use crate::gtk_ui::util::run_blocking;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, DropDown, Label, Orientation, PolicyType, ScrolledWindow,
    Spinner,
};
use nuvio_app::AppCore;
use nuvio_core::catalog::{MetaPreview, PosterShape};
use nuvio_store::library::{LibraryItem, ProgressEntry};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Favorites,
    Continue,
    History,
    Downloads,
}

pub struct LibraryScreen {
    pub root: GtkBox,
    core: Arc<AppCore>,
    on_open: Rc<dyn Fn(MetaPreview)>,
    on_continue: Rc<dyn Fn(ProgressEntry)>,
    body: GtkBox,
    chips: RefCell<Vec<(Tab, Button)>>,
    generation: Rc<Cell<u64>>,
    favorites: RefCell<Vec<LibraryItem>>,
    kind: RefCell<String>,
    sort: RefCell<String>,
    shown: Cell<usize>,
    loaded: Cell<bool>,
}

impl LibraryScreen {
    pub fn new(
        core: Arc<AppCore>,
        on_open: Rc<dyn Fn(MetaPreview)>,
        on_continue: Rc<dyn Fn(ProgressEntry)>,
    ) -> Rc<Self> {
        let root = GtkBox::new(Orientation::Vertical, 0);
        root.set_direction(crate::gtk_ui::i18n::text_direction());

        let heading = Label::new(Some(&t("المكتبة")));
        heading.add_css_class("screen-title");
        heading.set_xalign(crate::gtk_ui::i18n::start_align());
        heading.set_halign(Align::Fill);
        heading.set_margin_top(20);
        heading.set_margin_start(32);
        heading.set_margin_end(32);
        root.append(&heading);

        let chips = GtkBox::new(Orientation::Horizontal, 8);
        chips.set_direction(crate::gtk_ui::i18n::text_direction());
        chips.set_margin_top(12);
        chips.set_margin_bottom(8);
        chips.set_margin_start(32);
        chips.set_margin_end(32);
        root.append(&chips);

        let body = GtkBox::new(Orientation::Vertical, 18);
        body.set_direction(crate::gtk_ui::i18n::text_direction());
        let scroll = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .vexpand(true)
            .child(&body)
            .build();
        root.append(&scroll);

        let screen = Rc::new(Self {
            root,
            core,
            on_open,
            on_continue,
            body,
            chips: RefCell::new(Vec::new()),
            generation: Rc::new(Cell::new(0)),
            favorites: RefCell::new(Vec::new()),
            kind: RefCell::new("all".into()),
            sort: RefCell::new("addedDesc".into()),
            shown: Cell::new(60),
            loaded: Cell::new(false),
        });
        for (tab, label) in [
            (Tab::Continue, t("متابعة المشاهدة")),
            (Tab::Favorites, t("المفضلة")),
            (Tab::History, t("السجل")),
            (Tab::Downloads, t("التنزيلات")),
        ] {
            let chip = Button::with_label(&label);
            chip.add_css_class("chip");
            {
                let screen = screen.clone();
                chip.connect_clicked(move |_| screen.reload(tab));
            }
            chips.append(&chip);
            screen.chips.borrow_mut().push((tab, chip));
        }
        screen
    }

    /// Loads the first tab the first time the screen is opened.
    pub fn ensure_loaded(self: &Rc<Self>) {
        if self.loaded.replace(true) {
            return;
        }
        self.reload(Tab::Continue);
    }

    /// The active profile changed: reload its data on the next visit.
    pub fn invalidate(&self) {
        self.loaded.set(false);
    }

    fn set_tab(&self, tab: Tab) {
        for (item, chip) in self.chips.borrow().iter() {
            if *item == tab {
                chip.add_css_class("active");
            } else {
                chip.remove_css_class("active");
            }
        }
    }

    fn reload(self: &Rc<Self>, tab: Tab) {
        self.set_tab(tab);
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        clear(&self.body);
        let spinner = Spinner::new();
        spinner.set_size_request(36, 36);
        spinner.set_margin_top(60);
        spinner.set_halign(Align::Center);
        spinner.start();
        self.body.append(&spinner);

        let core = self.core.clone();
        let screen = self.clone();
        run_blocking(
            "nuvio-library",
            move || {
                let profile = core.active_profile();
                match tab {
                    Tab::Favorites => Ok::<Loaded, String>(Loaded::Favorites(
                        core.app_store.favorites(profile).map_err(|e| e.to_string())?,
                    )),
                    Tab::Continue => Ok::<Loaded, String>(Loaded::Continue(
                        core.app_store.progress(profile).map_err(|e| e.to_string())?,
                    )),
                    Tab::History => {
                        let progress = core.app_store.progress(profile).map_err(|e| e.to_string())?;
                        let watched = core.app_store.watched(profile).map_err(|e| e.to_string())?;
                        let entries = nuvio_store::library::history(&progress, &watched);
                        Ok::<Loaded, String>(Loaded::History(entries))
                    }
                    Tab::Downloads => Ok::<Loaded, String>(Loaded::Downloads(
                        core.app_store.downloads(profile).map_err(|e| e.to_string())?,
                    )),
                }
            },
            move |result| {
                if screen.generation.get() != generation {
                    return;
                }
                clear(&screen.body);
                match result {
                    Ok(loaded) => screen.render(loaded),
                    Err(error) => screen.message(&crate::gtk_ui::i18n::t_fmt("تعذّرت قراءة المكتبة: {}", &[format!("{}", error)])),
                }
            },
        );
    }

    fn render(self: &Rc<Self>, loaded: Loaded) {
        match loaded {
            Loaded::Favorites(items) => {
                *self.favorites.borrow_mut() = items;
                self.shown.set(60);
                self.render_favorites();
            }
            Loaded::Continue(entries) => {
                let selected =
                    nuvio_store::library::continue_watching(&entries, nuvio_store::library::CONTINUE_WATCHING_LIMIT);
                if selected.is_empty() {
                    self.message(&t("لا شيء قيد المشاهدة."));
                    return;
                }
                // The web library uses a responsive grid (`.cw-grid`), not a Home-style row.
                // A Grid, not a FlowBox: a FlowBox justifies and stretches its cells.
                let grid = components::poster_grid(18, 18);
                grid.set_margin_start(32);
                grid.set_margin_end(32);
                grid.set_margin_top(4);
                grid.set_margin_bottom(24);
                // Continues cards are wider than posters; compute how many fit instead of fixing
                // a column count that would force the window wider than the screen.
                let columns = components::grid_columns(
                    components::content_width(&self.root) - 64,
                    crate::gtk_ui::px(components::CONTINUE_WIDTH),
                    18,
                );
                for entry in &selected {
                    let card = components::continue_card(entry, &self.on_continue);
                    components::grid_append(&grid, &card, columns);
                }
                self.body.append(&grid);
            }
            Loaded::Downloads(items) => {
                if items.is_empty() {
                    self.message(&t("لا تنزيلات."));
                    return;
                }
                let screen = self.clone();
                let list = GtkBox::new(Orientation::Vertical, 8);
                list.set_margin_start(32);
                list.set_margin_end(32);
                list.set_direction(crate::gtk_ui::i18n::text_direction());
                let folder = nuvio_app::services::downloads::chosen_folder(&self.core.app_store);
                for item in items {
                    let row = GtkBox::new(Orientation::Horizontal, 10);
                    row.set_direction(crate::gtk_ui::i18n::text_direction());
                    row.add_css_class("download-row");
                    let text = GtkBox::new(Orientation::Vertical, 2);
                    text.set_hexpand(true);
                    text.set_direction(crate::gtk_ui::i18n::text_direction());
                    let title = Label::new(Some(&item.title));
                    title.add_css_class("episode-title");
                    title.set_xalign(crate::gtk_ui::i18n::start_align());
                    title.set_halign(Align::Fill);
                    title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                    let percent = if let Some(total) = item.total_bytes.filter(|total| *total > 0) {
                        item.downloaded_bytes as f64 / total as f64 * 100.0
                    } else {
                        0.0
                    };
                    let status = match item.status {
                        nuvio_core::downloads::DownloadStatus::Downloading => {
                            crate::gtk_ui::i18n::t_fmt("قيد التنزيل — {}%", &[format!("{:.0}", percent)])
                        }
                        nuvio_core::downloads::DownloadStatus::Paused => t("متوقف"),
                        nuvio_core::downloads::DownloadStatus::Completed => t("مكتمل"),
                        nuvio_core::downloads::DownloadStatus::Failed => crate::gtk_ui::i18n::t_fmt("فشل{}", &[format!("{}", item.error_message
                                .as_deref()
                                .map(|error| format!(": {}", crate::gtk_ui::i18n::localize(error)))
                                .unwrap_or_default())]),
                    };
                    let details = Label::new(Some(&format!("{} · {}", item.file_name, status)));
                    details.add_css_class("muted");
                    details.set_xalign(crate::gtk_ui::i18n::start_align());
                    details.set_halign(Align::Fill);
                    details.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                    text.append(&title);
                    text.append(&details);
                    let bar = gtk4::ProgressBar::new();
                    bar.set_fraction((percent / 100.0).clamp(0.0, 1.0));
                    bar.add_css_class("download-progress");
                    text.append(&bar);
                    row.append(&text);

                    if matches!(item.status, nuvio_core::downloads::DownloadStatus::Downloading) {
                        let cancel = Button::with_label(&t("إلغاء"));
                        cancel.add_css_class("secondary");
                        let core = screen.core.clone();
                        let id = item.id.clone();
                        let screen = screen.clone();
                        cancel.connect_clicked(move |_| {
                            core.downloads.cancel(&id);
                            let _ = core.app_store.edit_downloads(core.active_profile(), |items| {
                                if let Some(found) = items.iter_mut().find(|item| item.id == id) {
                                    found.status = nuvio_core::downloads::DownloadStatus::Paused;
                                }
                            });
                            screen.reload(Tab::Downloads);
                        });
                        row.append(&cancel);
                    }
                    if matches!(item.status, nuvio_core::downloads::DownloadStatus::Completed) {
                        let open = Button::with_label(&t("فتح المجلد"));
                        open.add_css_class("secondary");
                        let path = folder.clone();
                        open.connect_clicked(move |_| {
                            nuvio_app::services::downloads::open_folder(&path);
                        });
                        row.append(&open);
                    }
                    let remove = Button::with_label(&t("إزالة"));
                    remove.add_css_class("secondary");
                    {
                        let core = screen.core.clone();
                        let id = item.id.clone();
                        let file_name = item.file_name.clone();
                        let folder = folder.clone();
                        let screen = screen.clone();
                        remove.connect_clicked(move |_| {
                            nuvio_app::services::downloads::remove_files(&folder, &file_name);
                            let _ = core.app_store.edit_downloads(core.active_profile(), |items| {
                                items.retain(|item| item.id != id);
                            });
                            screen.reload(Tab::Downloads);
                        });
                    }
                    row.append(&remove);
                    list.append(&row);
                }
                self.body.append(&list);
            }
            Loaded::History(entries) => {
                if entries.is_empty() {
                    self.message(&t("السجل فارغ."));
                    return;
                }
                let list = GtkBox::new(Orientation::Vertical, 8);
                list.set_margin_start(32);
                list.set_margin_end(32);
                list.set_direction(crate::gtk_ui::i18n::text_direction());
                for entry in entries {
                    let row_box = GtkBox::new(Orientation::Horizontal, 8);
                    row_box.set_direction(crate::gtk_ui::i18n::text_direction());
                    row_box.add_css_class("episode-row");
                    let play = Button::new();
                    play.add_css_class("episode-play");
                    play.set_hexpand(true);
                    let line = GtkBox::new(Orientation::Horizontal, 12);
                    line.set_direction(crate::gtk_ui::i18n::text_direction());
                    // The web history row has a 52×78 poster thumbnail (`.history-thumb`).
                    let thumb = ArtworkWidget::new(
                        crate::gtk_ui::px(52),
                        crate::gtk_ui::px(78),
                        6.0,
                    );
                    if let Some(url) = entry.poster.as_deref().or(entry.background.as_deref()) {
                        let thumb = thumb.clone();
                        image_loader::load_texture_async(url, move |texture| thumb.set_texture(texture));
                    }
                    line.append(&thumb);
                    let text = GtkBox::new(Orientation::Vertical, 2);
                    text.set_hexpand(true);
                    text.set_direction(crate::gtk_ui::i18n::text_direction());
                    let title = Label::new(Some(&entry.title));
                    title.add_css_class("episode-title");
                    title.set_xalign(crate::gtk_ui::i18n::start_align());
                    title.set_halign(Align::Fill);
                    title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                    text.append(&title);
                    let mut details = String::new();
                    if let (Some(season), Some(episode)) = (entry.season, entry.episode) {
                        details = format!("S{season:02}E{episode:02}");
                        if let Some(name) = entry.episode_title.as_deref() {
                            details.push_str(" · ");
                            details.push_str(name);
                        }
                    } else if entry.completed {
                        details = t("مكتمل");
                    } else if entry.in_progress {
                        details = format!("{:.0}%", entry.fraction * 100.0);
                    }
                    if !details.is_empty() {
                        let details = Label::new(Some(&details));
                        details.add_css_class("muted");
                        details.set_xalign(crate::gtk_ui::i18n::start_align());
                        details.set_halign(Align::Fill);
                        details.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                        text.append(&details);
                    }
                    line.append(&text);
                    play.set_child(Some(&line));
                    let preview = meta_of_history(&entry);
                    let on_open = self.on_open.clone();
                    play.connect_clicked(move |_| on_open(preview.clone()));

                    let remove = Button::with_label(&t("إزالة"));
                    remove.add_css_class("secondary");
                    {
                        let screen = self.clone();
                        let key = entry.key.clone();
                        remove.connect_clicked(move |button| {
                            if button.label().as_deref() != Some(t("تأكيد؟").as_str()) {
                                button.set_label(&t("تأكيد؟"));
                                return;
                            }
                            let profile = screen.core.active_profile();
                            match screen.core.app_store.remove_history(profile, &key) {
                                Ok(_) => screen.reload(Tab::History),
                                Err(error) => screen.message(&crate::gtk_ui::i18n::t_fmt("تعذّر الإزالة: {}", &[format!("{}", error)])),
                            }
                        });
                    }
                    row_box.append(&remove);
                    row_box.append(&play);
                    list.append(&row_box);
                }
                self.body.append(&list);
            }
        }
    }

    fn render_favorites(self: &Rc<Self>) {
        clear(&self.body);
        let items = self.favorites.borrow().clone();
        if items.is_empty() {
            self.message(&t("لا عناوين محفوظة بعد."));
            return;
        }
        let kind = self.kind.borrow().clone();
        let sort = self.sort.borrow().clone();

        // Toolbar: type chips with counts + sort menu (the web `library-toolbar`).
        let toolbar = GtkBox::new(Orientation::Horizontal, 8);
        toolbar.set_direction(crate::gtk_ui::i18n::text_direction());
        toolbar.set_margin_start(32);
        toolbar.set_margin_end(32);
        toolbar.set_margin_bottom(12);
        let movies = items.iter().filter(|item| item.content_type == "movie").count();
        let series = items.len() - movies;
        for (key, label, count) in [
            ("all", t("الكل"), items.len()),
            ("movie", t("أفلام"), movies),
            ("series", t("مسلسلات"), series),
        ] {
            let chip = Button::with_label(&format!("{label} {count}"));
            chip.add_css_class("chip");
            if kind == key {
                chip.add_css_class("active");
            }
            {
                let screen = self.clone();
                let key = key.to_string();
                chip.connect_clicked(move |_| {
                    *screen.kind.borrow_mut() = key.clone();
                    screen.shown.set(60);
                    screen.render_favorites();
                });
            }
            toolbar.append(&chip);
        }
        let spacer = GtkBox::new(Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        toolbar.append(&spacer);
        let label = Label::new(Some(&t("ترتيب")));
        label.add_css_class("muted");
        toolbar.append(&label);
        let sorts = [
            ("addedDesc", t("أضيفت حديثاً")),
            ("addedAsc", t("أضيفت قديماً")),
            ("titleAsc", t("العنوان (أ–ي)")),
            ("titleDesc", t("العنوان (ي–أ)")),
        ];
        let labels: Vec<String> = sorts.iter().map(|(_, label)| label.clone()).collect();
        let label_refs: Vec<&str> = labels.iter().map(|s| s.as_str()).collect();
        let sort_drop = DropDown::from_strings(&label_refs);
        sort_drop.set_selected(
            sorts
                .iter()
                .position(|(key, _)| *key == sort)
                .unwrap_or(0) as u32,
        );
        {
            let screen = self.clone();
            let values: Vec<String> = sorts.iter().map(|(key, _)| (*key).to_string()).collect();
            sort_drop.connect_selected_notify(move |drop| {
                if let Some(value) = values.get(drop.selected() as usize) {
                    *screen.sort.borrow_mut() = value.clone();
                    screen.shown.set(60);
                    screen.render_favorites();
                }
            });
        }
        toolbar.append(&sort_drop);
        self.body.append(&toolbar);

        let mut list: Vec<LibraryItem> = items
            .into_iter()
            .filter(|item| {
                kind == "all" || (kind == "movie" && item.content_type == "movie")
                    || (kind == "series" && item.content_type != "movie")
            })
            .collect();
        match sort.as_str() {
            "addedAsc" => list.sort_by_key(|item| item.saved_at_epoch_ms),
            "titleAsc" => list.sort_by_key(|item| item.name.to_lowercase()),
            "titleDesc" => {
                list.sort_by_key(|item| item.name.to_lowercase());
                list.reverse();
            }
            _ => {
                list.sort_by_key(|item| item.saved_at_epoch_ms);
                list.reverse();
            }
        }
        if list.is_empty() {
            let empty = Label::new(Some(&t("لا عناصر من هذا النوع.")));
            empty.add_css_class("muted");
            empty.set_margin_start(32);
            empty.set_margin_top(20);
            empty.set_xalign(crate::gtk_ui::i18n::start_align());
            self.body.append(&empty);
            return;
        }

        let shown = self.shown.get().max(1);
        let grid = components::poster_grid(14, 18);
        grid.set_margin_start(32);
        grid.set_margin_end(32);
        let columns = components::grid_columns(
            components::content_width(&self.root) - 64,
            components::poster_width(),
            14,
        );
        for item in list.iter().take(shown) {
            let preview = meta_of_library(item);
            let card = components::meta_grid_card(&preview, &self.on_open);
            components::grid_append(&grid, &card, columns);
        }
        self.body.append(&grid);
        if list.len() > shown {
            let more = Button::with_label(&crate::gtk_ui::i18n::t_fmt("عرض المزيد ({})", &[format!("{}", list.len() - shown)]));
            more.add_css_class("link");
            more.set_margin_top(8);
            more.set_margin_start(32);
            more.set_halign(Align::Start);
            {
                let screen = self.clone();
                more.connect_clicked(move |_| {
                    screen.shown.set(screen.shown.get() + 60);
                    screen.render_favorites();
                });
            }
            self.body.append(&more);
        }
    }

    fn message(self: &Rc<Self>, text: &str) {
        clear(&self.body);
        let label = Label::new(Some(text));
        label.add_css_class("muted");
        label.set_margin_top(60);
        label.set_halign(Align::Center);
        self.body.append(&label);
    }
}

enum Loaded {
    Favorites(Vec<LibraryItem>),
    Continue(Vec<ProgressEntry>),
    History(Vec<nuvio_store::library::HistoryEntry>),
    Downloads(Vec<nuvio_core::downloads::DownloadItem>),
}

fn meta_of_library(item: &LibraryItem) -> MetaPreview {
    MetaPreview {
        id: item.id.clone(),
        content_type: item.content_type.clone(),
        name: item.name.clone(),
        poster: item.poster.clone(),
        banner: item.banner.clone(),
        logo: item.logo.clone(),
        poster_shape: PosterShape::Poster,
        description: item.description.clone(),
        release_info: item.release_info.clone(),
        raw_release_date: None,
        imdb_rating: item.imdb_rating.clone(),
        genres: item.genres.clone(),
        landscape_poster: None,
        runtime: None,
        status: None,
        raw_poster_url: None,
        raw_landscape_poster_url: None,
    }
}

fn meta_of_history(entry: &nuvio_store::library::HistoryEntry) -> MetaPreview {
    MetaPreview {
        id: entry.meta_id.clone(),
        content_type: entry.meta_type.clone(),
        name: entry.title.clone(),
        poster: entry.poster.clone(),
        banner: entry.background.clone(),
        logo: None,
        poster_shape: PosterShape::Poster,
        description: None,
        release_info: entry.episode_title.clone(),
        raw_release_date: None,
        imdb_rating: None,
        genres: Vec::new(),
        landscape_poster: None,
        runtime: None,
        status: None,
        raw_poster_url: None,
        raw_landscape_poster_url: None,
    }
}

fn clear(container: &GtkBox) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}
