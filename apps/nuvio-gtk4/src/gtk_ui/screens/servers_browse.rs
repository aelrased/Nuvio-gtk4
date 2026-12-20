//! Media-server browser: a connection's libraries, then one library's catalog with
//! paging. Clicking a card plays it through the server stream resolver (the web
//! `ServersPanel.play` flow: `srv1:` card → `server_stream` key → play).

use crate::gtk_ui::components;
use crate::gtk_ui::i18n::t;
use crate::gtk_ui::util::run_blocking;
use gtk4::prelude::*;
use gtk4::{Align, Box as GtkBox, Button, Grid, Label, Orientation, PolicyType, ScrolledWindow, Spinner};
use nuvio_app::AppCore;
use nuvio_core::catalog::MetaPreview;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

pub struct ServersBrowseScreen {
    pub root: ScrolledWindow,
    body: GtkBox,
    core: Arc<AppCore>,
    on_play: Rc<dyn Fn(String, MetaPreview)>,
    on_back: Rc<dyn Fn()>,
    heading: Label,
    libraries_box: GtkBox,
    grid: RefCell<Option<Grid>>,
    columns: Cell<u32>,
    spinner: RefCell<Option<Spinner>>,
    loading: Cell<bool>,
    skip: Cell<Option<u32>>,
    shown: RefCell<HashSet<String>>,
    connection_id: RefCell<String>,
    connection_name: RefCell<String>,
    library_id: RefCell<String>,
    generation: Cell<u64>,
}

impl ServersBrowseScreen {
    pub fn new(
        core: Arc<AppCore>,
        on_play: Rc<dyn Fn(String, MetaPreview)>,
        on_back: Rc<dyn Fn()>,
    ) -> Rc<Self> {
        let body = GtkBox::new(Orientation::Vertical, 14);
        body.set_direction(crate::gtk_ui::i18n::text_direction());
        let root = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .child(&body)
            .build();
        root.set_hexpand(true);
        root.set_vexpand(true);
        let heading = Label::new(None);
        heading.add_css_class("screen-title");
        heading.set_xalign(crate::gtk_ui::i18n::start_align());
        heading.set_halign(Align::Fill);
        heading.set_margin_top(20);
        heading.set_margin_start(32);
        heading.set_margin_end(32);
        body.append(&heading);
        let libraries_box = GtkBox::new(Orientation::Horizontal, 8);
        libraries_box.set_margin_start(32);
        libraries_box.set_margin_end(32);
        body.append(&libraries_box);

        let screen = Rc::new(Self {
            root,
            body,
            core,
            on_play,
            on_back,
            heading,
            libraries_box,
            grid: RefCell::new(None),
            columns: Cell::new(1),
            spinner: RefCell::new(None),
            loading: Cell::new(false),
            skip: Cell::new(None),
            shown: RefCell::new(HashSet::new()),
            connection_id: RefCell::new(String::new()),
            connection_name: RefCell::new(String::new()),
            library_id: RefCell::new(String::new()),
            generation: Cell::new(0),
        });
        {
            let target = screen.clone();
            components::load_on_scroll(&screen_root(&target), 320.0, move || {
                if target.loading.get() || target.skip.get().is_none() {
                    return;
                }
                target.load_page(false);
            });
        }
        screen
    }

    /// The connection this page is showing (Back restores it from the history stack).
    pub fn open_args(&self) -> (String, String) {
        (
            self.connection_id.borrow().clone(),
            self.connection_name.borrow().clone(),
        )
    }

    pub fn open(self: &Rc<Self>, connection_id: &str, name: &str) {
        if let Some(back) = self.body.first_child().and_then(|child| child.downcast::<Button>().ok()) {
            self.body.remove(&back);
        }
        let back = components::back_button({
            let on_back = self.on_back.clone();
            move || on_back()
        });
        self.body.prepend(&back);
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        *self.connection_id.borrow_mut() = connection_id.to_string();
        *self.connection_name.borrow_mut() = name.to_string();
        self.heading.set_text(name);
        clear_children(&self.libraries_box);
        self.reset_catalog();
        self.loading.set(false);

        let core = self.core.clone();
        let screen = self.clone();
        let connection_id = connection_id.to_string();
        let profile = core.active_profile();
        run_blocking(
            "nuvio-servers-libraries",
            move || core.runtime.block_on(nuvio_app::services::servers::libraries(&core.app_store, profile, &connection_id)),
            move |result: Result<Vec<nuvio_app::services::servers::Library>, String>| {
                if screen.generation.get() != generation {
                    return;
                }
                match result {
                    Ok(libraries) => {
                        if libraries.is_empty() {
                            let empty = Label::new(Some(&t("لا مكتبات في هذا السيرفر.")));
                            empty.add_css_class("muted");
                            screen.libraries_box.append(&empty);
                            return;
                        }
                        let first = libraries.first().cloned();
                        for library in libraries {
                            let button = Button::with_label(&library.name);
                            button.add_css_class("secondary");
                            let target = screen.clone();
                            let library_id = library.id.clone();
                            button.connect_clicked(move |_| {
                                target.open_library(&library_id);
                            });
                            screen.libraries_box.append(&button);
                        }
                        if let Some(first) = first {
                            screen.open_library(&first.id);
                        }
                    }
                    Err(error) => {
                        let label = Label::new(Some(&crate::gtk_ui::i18n::t_fmt("تعذّر تحميل المكتبات: {}", &[format!("{}", error)])));
                        label.add_css_class("muted");
                        screen.libraries_box.append(&label);
                    }
                }
            },
        );
    }

    fn open_library(self: &Rc<Self>, library_id: &str) {
        *self.library_id.borrow_mut() = library_id.to_string();
        self.reset_catalog();
        self.load_page(true);
    }

    fn reset_catalog(&self) {
        for widget in [
            self.grid.borrow().clone().map(|w| w.upcast::<gtk4::Widget>()),
            self.spinner.borrow().clone().map(|w| w.upcast::<gtk4::Widget>()),
        ]
        .into_iter()
        .flatten()
        {
            self.body.remove(&widget);
        }
        *self.grid.borrow_mut() = None;
        *self.spinner.borrow_mut() = None;
        self.skip.set(None);
        self.shown.borrow_mut().clear();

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
        spinner.set_margin_bottom(24);
        spinner.set_visible(false);
        self.body.append(&spinner);
        *self.spinner.borrow_mut() = Some(spinner);
    }

    fn load_page(self: &Rc<Self>, reset: bool) {
        if self.loading.replace(true) {
            return;
        }
        let connection_id = self.connection_id.borrow().clone();
        let library_id = self.library_id.borrow().clone();
        if connection_id.is_empty() || library_id.is_empty() {
            self.loading.set(false);
            return;
        }
        let skip = if reset { 0 } else { self.skip.get().unwrap_or(0) };
        let generation = self.generation.get();
        let core = self.core.clone();
        let screen = self.clone();
        if let Some(spinner) = self.spinner.borrow().as_ref() {
            spinner.set_visible(true);
        }
        run_blocking(
            "nuvio-servers-catalog",
            move || {
                core.runtime.block_on(nuvio_app::services::servers::catalog(
                    &core.app_store,
                    core.active_profile(),
                    &connection_id,
                    &library_id,
                    skip,
                ))
            },
            move |result: Result<nuvio_core::catalog::CatalogPage, String>| {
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
                        if let Some(grid) = screen.grid.borrow().clone() {
                            let connection_id = screen.connection_id.borrow().clone();
                            for item in page.items {
                                if !screen.shown.borrow_mut().insert(item.stable_key()) {
                                    continue;
                                }
                                let on_open: Rc<dyn Fn(MetaPreview)> = {
                                    let on_play = screen.on_play.clone();
                                    let connection_id = connection_id.clone();
                                    Rc::new(move |preview: MetaPreview| {
                                        on_play(connection_id.clone(), preview)
                                    })
                                };
                                let card = components::meta_grid_card(&item, &on_open);
                                components::grid_append(&grid, &card, screen.columns.get());
                            }
                        }
                    }
                    Err(error) => {
                        let label = Label::new(Some(&crate::gtk_ui::i18n::t_fmt("تعذّر تحميل الكتالوج: {}", &[format!("{}", error)])));
                        label.add_css_class("muted");
                        screen.body.append(&label);
                    }
                }
            },
        );
    }
}

fn screen_root(screen: &ServersBrowseScreen) -> ScrolledWindow {
    screen.root.clone()
}

fn clear_children(container: &GtkBox) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}
