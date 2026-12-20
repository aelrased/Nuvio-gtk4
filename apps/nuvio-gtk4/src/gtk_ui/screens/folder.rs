//! Read-only collection folder: items of the folder's addon catalogs, with paging.

use crate::gtk_ui::i18n::t;
use crate::gtk_ui::components;
use crate::gtk_ui::util::run_blocking;
use gtk4::prelude::*;
use gtk4::{Align, Box as GtkBox, Button, Grid, Label, Orientation, PolicyType, ScrolledWindow, Spinner};
use nuvio_app::services::collections::{self, CollectionView, FolderSource, FolderView};
use nuvio_app::services::{tmdb, trakt};
use nuvio_app::AppCore;
use nuvio_core::catalog::MetaPreview;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

pub struct FolderScreen {
    pub root: ScrolledWindow,
    core: Arc<AppCore>,
    on_open: Rc<dyn Fn(MetaPreview)>,
    on_back: Rc<dyn Fn()>,
    body: GtkBox,
    grid: Rc<RefCell<Option<Grid>>>,
    columns: Rc<Cell<u32>>,
    spinner: Rc<RefCell<Option<Spinner>>>,
    loading: Cell<bool>,
    generation: Rc<Cell<u64>>,
    skip: Cell<Option<u32>>,
    source: RefCell<Option<FolderSource>>,
    collection: RefCell<Option<CollectionView>>,
    folder: RefCell<Option<FolderView>>,
    sources: RefCell<Vec<FolderSource>>,
    source_index: Cell<usize>,
    chips: GtkBox,
    chips_scroll: ScrolledWindow,
}

impl FolderScreen {
    pub fn new(core: Arc<AppCore>, on_open: Rc<dyn Fn(MetaPreview)>, on_back: Rc<dyn Fn()>) -> Rc<Self> {
        let body = GtkBox::new(Orientation::Vertical, 14);
        body.set_direction(crate::gtk_ui::i18n::text_direction());
        let chips = GtkBox::new(Orientation::Horizontal, 6);
        chips.set_direction(crate::gtk_ui::i18n::text_direction());
        chips.set_halign(Align::Start);
        // Dozens of sources must scroll sideways instead of forcing the window wider than the
        // screen (all chips were one unwrappable row before).
        let chips_scroll = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::External)
            .vscrollbar_policy(PolicyType::Never)
            .child(&chips)
            .height_request(crate::gtk_ui::px(48))
            .build();
        chips_scroll.add_css_class("chips-scroll");
        components::drag_to_scroll(&chips_scroll, &chips);
        chips_scroll.set_direction(crate::gtk_ui::i18n::text_direction());
        let root = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .child(&body)
            .build();
        root.set_hexpand(true);
        root.set_vexpand(true);
        let screen = Rc::new(Self {
            root,
            core,
            on_open,
            on_back,
            body,
            grid: Rc::new(RefCell::new(None)),
            columns: Rc::new(Cell::new(1)),
            spinner: Rc::new(RefCell::new(None)),
            loading: Cell::new(false),
            generation: Rc::new(Cell::new(0)),
            skip: Cell::new(None),
            source: RefCell::new(None),
            collection: RefCell::new(None),
            folder: RefCell::new(None),
            sources: RefCell::new(Vec::new()),
            source_index: Cell::new(0),
            chips,
            chips_scroll,
        });
        // Infinite scroll: the end of the grid loads the folder's next page by itself.
        {
            let target = screen.clone();
            components::load_on_scroll(&screen.root, 320.0, move || {
                if target.loading.get() || target.skip.get().is_none() {
                    return;
                }
                target.load(false);
            });
        }
        screen
    }

    /// The collection folder this page is showing (Back restores it from the history stack).
    pub fn open_args(&self) -> Option<(CollectionView, FolderView)> {
        Some((self.collection.borrow().clone()?, self.folder.borrow().clone()?))
    }

    pub fn open(self: &Rc<Self>, collection: CollectionView, folder: FolderView) {
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        while let Some(child) = self.body.first_child() {
            self.body.remove(&child);
        }
        let back = components::back_button({
            let on_back = self.on_back.clone();
            move || on_back()
        });
        self.body.append(&back);
        let heading = Label::new(Some(&folder.title));
        heading.add_css_class("screen-title");
        heading.set_xalign(crate::gtk_ui::i18n::start_align());
        heading.set_halign(Align::Fill);
        heading.set_margin_top(20);
        heading.set_margin_start(32);
        heading.set_margin_end(32);
        self.body.append(&heading);
        while let Some(child) = self.chips.first_child() {
            self.chips.remove(&child);
        }
        for (index, source) in folder.sources.iter().enumerate() {
            let label = if source.genre.as_deref().is_some_and(|text| !text.trim().is_empty()) {
                source.genre.clone().unwrap_or_default()
            } else {
                source.label.clone()
            };
            let chip = Button::with_label(&label);
            chip.add_css_class("chip");
            if index == 0 {
                chip.add_css_class("active");
            }
            let screen = self.clone();
            chip.connect_clicked(move |_| {
                screen.source_index.set(index);
                let mut position = 0;
                let mut child = screen.chips.first_child();
                while let Some(widget) = child {
                    let next = widget.next_sibling();
                    if let Ok(button) = widget.downcast::<Button>() {
                        if position == index {
                            button.add_css_class("active");
                        } else {
                            button.remove_css_class("active");
                        }
                    }
                    position += 1;
                    child = next;
                }
                screen.load(true);
            });
            self.chips.append(&chip);
        }
        self.body.append(&self.chips_scroll);
        {
            let scroll = self.chips_scroll.clone();
            let rtl = crate::gtk_ui::i18n::text_direction() == gtk4::TextDirection::Rtl;
            let mut ticks = 0u32;
            gtk4::glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
                ticks += 1;
                let adjustment = scroll.hadjustment();
                if adjustment.upper() > adjustment.page_size() {
                    // Start edge: maximum in RTL, minimum in LTR.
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
        let grid = components::poster_grid(14, 18);
        grid.set_margin_start(32);
        grid.set_margin_end(32);
        self.columns.set(components::grid_columns(
            components::content_width(&self.root) - 64,
            components::poster_width(),
            14,
        ));
        self.body.append(&grid);
        *self.grid.borrow_mut() = Some(grid);
        let spinner = Spinner::new();
        spinner.set_size_request(28, 28);
        spinner.set_halign(Align::Center);
        spinner.set_margin_bottom(20);
        spinner.set_visible(false);
        self.body.append(&spinner);
        *self.spinner.borrow_mut() = Some(spinner);

        *self.collection.borrow_mut() = Some(collection.clone());
        *self.folder.borrow_mut() = Some(folder.clone());
        let supported: Vec<FolderSource> = folder
            .sources
            .iter()
            .filter(|source| matches!(source.provider.as_str(), "addon" | "tmdb" | "trakt"))
            .cloned()
            .collect();
        *self.sources.borrow_mut() = supported.clone();
        self.source_index.set(0);
        let source = supported.first().cloned();
        let Some(source) = source else {
            let note = Label::new(Some(&t("هذا المجلد لا يحتوي مصادر إضافات مثبتة.")));
            note.add_css_class("muted");
            note.set_halign(Align::Center);
            note.set_margin_top(30);
            self.body.append(&note);
            return;
        };
        *self.source.borrow_mut() = Some(source);
        let _ = collection;
        self.skip.set(None);
        self.loading.set(false);
        self.load(true);
        let _ = generation;
    }

    fn load(self: &Rc<Self>, reset: bool) {
        if reset {
            // Another source (or a reopened folder): the page in flight belongs to the old one.
            self.loading.set(false);
            self.generation.set(self.generation.get() + 1);
        }
        if self.loading.replace(true) {
            return;
        }
        let Some(source) = self.sources.borrow().get(self.source_index.get()).cloned() else {
            return;
        };
        let Some(grid) = self.grid.borrow().clone() else { return };
        if reset {
            while let Some(child) = grid.first_child() {
                grid.remove(&child);
            }
        }
        let skip = if reset { None } else { self.skip.get() };
        let generation = self.generation.get();
        let core = self.core.clone();
        let screen = self.clone();
        let collection = self.collection.borrow().clone();
        let folder = self.folder.borrow().clone();
        if let Some(spinner) = self.spinner.borrow().as_ref() {
            spinner.set_visible(true);
        }
        run_blocking(
            "nuvio-folder",
            move || {
                let profile = core.active_profile();
                match source.provider.as_str() {
                    "tmdb" => {
                        let (Some(collection), Some(folder)) = (collection.clone(), folder.clone()) else {
                            return Err(t("بيانات المجموعة غير متاحة."));
                        };
                        let stored = core
                            .app_store
                            .collections(profile)
                            .ok()
                            .flatten()
                            .unwrap_or_else(|| serde_json::Value::Null);
                        let source_id = source.source_id.clone().unwrap_or_default();
                        let Some(tmdb_source) = collections::tmdb_source(
                            &stored,
                            &collection.id,
                            &folder.id,
                            &source_id,
                        ) else {
                            return Err(t("مصدر TMDB غير متاح."));
                        };
                        let Some(access) = tmdb::access(&core.app_store, profile) else {
                            return Err(t("مفتاح TMDB غير مضبوط."));
                        };
                        core.runtime.block_on(tmdb::page(
                            &core.client,
                            &access,
                            &tmdb_source,
                            skip.unwrap_or(1),
                        ))
                    }
                    "addon" => {
                        core.runtime.block_on(nuvio_app::api::catalog_page(
                            &core,
                            &source.key,
                            skip,
                            source.genre.as_deref(),
                        ))
                    }
                    "trakt" => {
                        let collection = collection.clone();
                        let folder = folder.clone();
                        let (Some(collection), Some(folder)) = (collection, folder) else {
                            return Err(t("بيانات المجموعة غير متاحة."));
                        };
                        let stored = core
                            .app_store
                            .collections(profile)
                            .ok()
                            .flatten()
                            .unwrap_or_else(|| serde_json::Value::Null);
                        let source_id = source.source_id.clone().unwrap_or_default();
                        let Some(trakt_source) = collections::trakt_source(
                            &stored,
                            &collection.id,
                            &folder.id,
                            &source_id,
                        ) else {
                            return Err(t("مصدر Trakt غير متاح."));
                        };
                        let client_id = nuvio_app::services::tracking::trakt_client_id(
                            &core.app_store,
                            profile,
                        )
                        .ok_or_else(|| t("مفتاح Trakt غير مضبوط."))?;
                        core.runtime.block_on(trakt::list_items_page(
                            &client_id,
                            &trakt_source,
                            skip.unwrap_or(1),
                        ))
                    }
                    _ => Err(t("مصدر غير مدعوم.")),
                }
            },
            move |result| {
                if screen.generation.get() != generation {
                    return;
                }
                screen.loading.set(false);
                if let Some(spinner) = screen.spinner.borrow().as_ref() {
                    spinner.set_visible(false);
                }
                match result {
                    Ok(page) => {
                        screen.skip.set(page.next_skip);
                        for item in page.items {
                            let card = components::meta_grid_card(&item, &screen.on_open);
                            components::grid_append(&grid, &card, screen.columns.get());
                        }
                    }
                    Err(error) => {
                        eprintln!("[gtk4] folder: {error}");
                        if reset {
                            let note = Label::new(Some(&crate::gtk_ui::i18n::t_fmt("تعذّر تحميل المجلد: {}", &[format!("{}", error)])));
                            note.add_css_class("muted");
                            note.set_margin_top(30);
                            note.set_halign(Align::Center);
                            screen.body.append(&note);
                        }
                    }
                }
            },
        );
    }
}
