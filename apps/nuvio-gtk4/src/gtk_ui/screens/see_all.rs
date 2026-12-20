//! "See all" page: one Home catalog with infinite paging (`api::catalog_page`).

use crate::gtk_ui::components;
use crate::gtk_ui::util::run_blocking;
use gtk4::prelude::*;
use gtk4::{Align, Box as GtkBox, Button, Grid, Label, Orientation, PolicyType, ScrolledWindow, Spinner};
use nuvio_app::AppCore;
use nuvio_core::catalog::MetaPreview;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

pub struct SeeAllScreen {
    pub root: ScrolledWindow,
    body: GtkBox,
    core: Arc<AppCore>,
    on_open: Rc<dyn Fn(MetaPreview)>,
    on_back: Rc<dyn Fn()>,
    heading: Label,
    grid: RefCell<Option<Grid>>,
    columns: Cell<u32>,
    spinner: RefCell<Option<Spinner>>,
    loading: Cell<bool>,
    skip: Cell<Option<u32>>,
    shown: RefCell<HashSet<String>>,
    key: RefCell<String>,
    generation: Cell<u64>,
}

impl SeeAllScreen {
    pub fn new(core: Arc<AppCore>, on_open: Rc<dyn Fn(MetaPreview)>, on_back: Rc<dyn Fn()>) -> Rc<Self> {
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

        let screen = Rc::new(Self {
            root,
            body,
            core,
            on_open,
            on_back,
            heading,
            grid: RefCell::new(None),
            columns: Cell::new(1),
            spinner: RefCell::new(None),
            loading: Cell::new(false),
            skip: Cell::new(None),
            shown: RefCell::new(HashSet::new()),
            key: RefCell::new(String::new()),
            generation: Cell::new(0),
        });
        // Infinite scroll: reaching the end of the page fetches the next one (the web's sentinel).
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

    /// The catalog this page is showing (Back restores it from the history stack).
    pub fn open_args(&self) -> (String, String) {
        (self.heading.text().to_string(), self.key.borrow().clone())
    }

    pub fn open(self: &Rc<Self>, title: &str, key: &str) {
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
        *self.key.borrow_mut() = key.to_string();
        self.heading.set_text(title);
        for widget in [self.grid.borrow().clone().map(|w| w.upcast::<gtk4::Widget>()), self.spinner.borrow().clone().map(|w| w.upcast::<gtk4::Widget>())]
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

        self.loading.set(false);
        self.load(true);
    }

    fn load(self: &Rc<Self>, reset: bool) {
        if self.loading.replace(true) {
            return;
        }
        let key = self.key.borrow().clone();
        let skip = if reset { None } else { self.skip.get() };
        let generation = self.generation.get();
        let core = self.core.clone();
        let screen = self.clone();
        if let Some(spinner) = self.spinner.borrow().as_ref() {
            spinner.set_visible(true);
        }
        run_blocking(
            "nuvio-see-all-page",
            move || core.runtime.block_on(nuvio_app::api::catalog_page(&core, &key, skip, None)),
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
                        if let Some(grid) = screen.grid.borrow().clone() {
                            for item in page.items {
                                if !screen.shown.borrow_mut().insert(item.stable_key()) {
                                    continue;
                                }
                                let card = components::meta_grid_card(&item, &screen.on_open);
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
