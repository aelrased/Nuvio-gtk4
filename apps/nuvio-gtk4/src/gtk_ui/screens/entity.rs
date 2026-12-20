//! TMDB entity page: person, studio or network with its header and titles (web `TmdbEntity`).

use crate::gtk_ui::artwork::ArtworkWidget;
use crate::gtk_ui::components;
use crate::gtk_ui::i18n::t;
use crate::gtk_ui::image_loader;
use crate::gtk_ui::util::run_blocking;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, FlowBox, FlowBoxChild, Label, Orientation, PolicyType,
    ScrolledWindow, Spinner,
};
use nuvio_app::services::tmdb::{company_header, company_titles, EntityHeader, MediaType};
use nuvio_app::AppCore;
use nuvio_core::catalog::MetaPreview;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

pub struct EntityScreen {
    pub root: ScrolledWindow,
    core: Arc<AppCore>,
    on_open: Rc<dyn Fn(MetaPreview)>,
    on_back: Rc<dyn Fn()>,
    body: GtkBox,
    generation: Rc<Cell<u64>>,
    kind: RefCell<String>,
    id: Cell<i64>,
    name: RefCell<String>,
    media: RefCell<String>,
    header: RefCell<Option<EntityHeader>>,
    items: RefCell<Vec<MetaPreview>>,
    next: Cell<Option<u32>>,
    loading: Cell<bool>,
}

impl EntityScreen {
    pub fn new(core: Arc<AppCore>, on_open: Rc<dyn Fn(MetaPreview)>, on_back: Rc<dyn Fn()>) -> Rc<Self> {
        let body = GtkBox::new(Orientation::Vertical, 16);
        body.set_direction(crate::gtk_ui::i18n::text_direction());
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
            generation: Rc::new(Cell::new(0)),
            kind: RefCell::new("person".into()),
            id: Cell::new(0),
            name: RefCell::new(String::new()),
            media: RefCell::new("all".into()),
            header: RefCell::new(None),
            items: RefCell::new(Vec::new()),
            next: Cell::new(None),
            loading: Cell::new(false),
        });
        // Infinite scroll: the end of a studio/network page loads the next one by itself.
        {
            let target = screen.clone();
            components::load_on_scroll(&screen.root, 320.0, move || {
                if target.loading.get() || target.next.get().is_none() {
                    return;
                }
                target.load(false);
            });
        }
        screen
    }

    /// The entity this page is showing (Back restores it from the history stack).
    pub fn open_args(&self) -> (String, i64, String) {
        (self.kind.borrow().clone(), self.id.get(), self.name.borrow().clone())
    }

    pub fn open(self: &Rc<Self>, kind: String, id: i64, name: String) {
        *self.kind.borrow_mut() = kind.clone();
        self.id.set(id);
        *self.name.borrow_mut() = name.clone();
        *self.media.borrow_mut() = if kind == "network" {
            "series".into()
        } else if kind == "person" {
            "all".into()
        } else {
            "movie".into()
        };
        *self.header.borrow_mut() = None;
        self.items.borrow_mut().clear();
        self.next.set(None);
        self.loading.set(false);
        self.load(true);
    }

    fn load(self: &Rc<Self>, reset: bool) {
        if self.loading.replace(true) {
            return;
        }
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        if reset {
            self.render_loading();
        }
        let core = self.core.clone();
        let screen = self.clone();
        let kind = self.kind.borrow().clone();
        let id = self.id.get();
        let media = self.media.borrow().clone();
        let page = if reset { 1 } else { self.next.get().unwrap_or(1) };
        run_blocking(
            "nuvio-entity",
            move || {
                core.runtime.block_on(async {
                    if kind == "person" {
                        let page = nuvio_app::api::tmdb_person(&core, id).await?;
                        Ok::<(EntityHeader, Vec<MetaPreview>, Option<u32>), String>((
                            page.header,
                            page.items,
                            None,
                        ))
                    } else {
                        let access = nuvio_app::services::tmdb::access(&core.app_store, core.active_profile())
                            .ok_or_else(|| "TMDB key not configured".to_string())?;
                        let header = company_header(&core.client, &access, &kind, id).await?;
                        let media_type = if media == "series" || media == "tv" {
                            MediaType::Tv
                        } else {
                            MediaType::Movie
                        };
                        let page = company_titles(&core.client, &access, &kind, id, media_type, page).await?;
                        Ok((header, page.items, page.next_skip))
                    }
                })
            },
            move |result| {
                if screen.generation.get() != generation {
                    return;
                }
                screen.loading.set(false);
                match result {
                    Ok((header, items, next)) => {
                        *screen.header.borrow_mut() = Some(header);
                        if reset {
                            *screen.items.borrow_mut() = items;
                        } else {
                            let mut all = screen.items.borrow_mut();
                            let mut seen: Vec<String> =
                                all.iter().map(|item| item.stable_key()).collect();
                            for item in items {
                                if !seen.contains(&item.stable_key()) {
                                    seen.push(item.stable_key());
                                    all.push(item);
                                }
                            }
                        }
                        screen.next.set(next);
                        screen.render();
                    }
                    Err(error) => screen.render_error(&error),
                }
            },
        );
    }

    fn render_loading(self: &Rc<Self>) {
        clear(&self.body);
        self.body.append(&self.back_button());
        let spinner = Spinner::new();
        spinner.set_size_request(36, 36);
        spinner.start();
        spinner.set_margin_top(40);
        spinner.set_halign(Align::Center);
        self.body.append(&spinner);
    }

    fn render_error(self: &Rc<Self>, error: &str) {
        clear(&self.body);
        self.body.append(&self.back_button());
        let label = Label::new(Some(&format!(
            "{} {}",
            t("تعذّر فتح هذه الصفحة:"),
            crate::gtk_ui::i18n::localize(error)
        )));
        label.add_css_class("muted");
        label.set_wrap(true);
        label.set_margin_top(40);
        label.set_margin_start(32);
        label.set_margin_end(32);
        label.set_halign(Align::Center);
        self.body.append(&label);
    }

    fn back_button(self: &Rc<Self>) -> Button {
        let back = components::back_button({
            let on_back = self.on_back.clone();
            move || on_back()
        });
        back.set_margin_top(16);
        back.set_margin_start(32);
        back
    }

    fn render(self: &Rc<Self>) {
        clear(&self.body);
        self.body.append(&self.back_button());
        let header = self.header.borrow().clone();
        let kind = self.kind.borrow().clone();
        let media = self.media.borrow().clone();
        let items = self.items.borrow().clone();
        let Some(header) = header else {
            return;
        };

        let head = GtkBox::new(Orientation::Horizontal, 26);
        head.set_direction(crate::gtk_ui::i18n::text_direction());
        head.set_margin_start(32);
        head.set_margin_end(32);
        head.set_margin_top(10);
        head.set_margin_bottom(22);

        // 170 px portrait for people, 170×96 white plate for studios/networks.
        let (width, height) = if kind == "person" {
            (170, 255)
        } else {
            (170, 96)
        };
        let artwork = ArtworkWidget::new(
            crate::gtk_ui::px(width),
            crate::gtk_ui::px(height),
            16.0,
        );
        if kind != "person" {
            artwork.add_css_class("entity-logo-plate");
        }
        if let Some(url) = header.image.as_deref().filter(|url| !url.trim().is_empty()) {
            let target = artwork.clone();
            image_loader::load_texture_async(url, move |texture| target.set_texture(texture));
        }
        head.append(&artwork);

        let text = GtkBox::new(Orientation::Vertical, 6);
        text.set_direction(crate::gtk_ui::i18n::text_direction());
        text.set_hexpand(true);
        text.set_valign(Align::Start);
        let mut label = match kind.as_str() {
            "person" => t("شخص"),
            "company" => t("استوديو"),
            _ => t("قناة"),
        };
        if let Some(subtitle) = header.subtitle.as_deref().filter(|value| !value.is_empty()) {
            label.push_str(" · ");
            label.push_str(subtitle);
        }
        let kind_label = Label::new(Some(&label));
        kind_label.add_css_class("muted");
        kind_label.set_xalign(crate::gtk_ui::i18n::start_align());
        kind_label.set_halign(Align::Fill);
        text.append(&kind_label);

        let name = Label::new(Some(&if header.name.is_empty() {
            self.name.borrow().clone()
        } else {
            header.name.clone()
        }));
        name.add_css_class("details-title");
        name.set_xalign(crate::gtk_ui::i18n::start_align());
        name.set_halign(Align::Fill);
        name.set_wrap(true);
        text.append(&name);
        for fact in &header.facts {
            let fact = Label::new(Some(fact));
            fact.add_css_class("muted");
            fact.set_xalign(crate::gtk_ui::i18n::start_align());
            fact.set_halign(Align::Fill);
            fact.set_wrap(true);
            text.append(&fact);
        }
        if let Some(description) = header.description.as_deref().filter(|text| !text.is_empty()) {
            let bio = Label::new(Some(description));
            bio.add_css_class("details-description");
            bio.set_xalign(crate::gtk_ui::i18n::start_align());
            bio.set_halign(Align::Fill);
            bio.set_wrap(true);
            bio.set_lines(6);
            bio.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            bio.set_max_width_chars(90);
            bio.set_margin_top(8);
            text.append(&bio);
        }
        head.append(&text);
        self.body.append(&head);

        if header.media.len() > 1 {
            let tabs = GtkBox::new(Orientation::Horizontal, 8);
            tabs.set_direction(crate::gtk_ui::i18n::text_direction());
            tabs.set_margin_start(32);
            tabs.set_margin_end(32);
            tabs.set_margin_bottom(14);
            let mut options = if kind == "person" {
                vec!["all".to_string()]
            } else {
                Vec::new()
            };
            options.extend(header.media.iter().cloned());
            for option in options {
                let chip = Button::with_label(&media_label(&option));
                chip.add_css_class("chip");
                if option == media {
                    chip.add_css_class("active");
                }
                {
                    let screen = self.clone();
                    let option = option.clone();
                    chip.connect_clicked(move |_| {
                        *screen.media.borrow_mut() = option.clone();
                        screen.items.borrow_mut().clear();
                        screen.next.set(None);
                        screen.load(true);
                    });
                }
                tabs.append(&chip);
            }
            self.body.append(&tabs);
        }

        let shown: Vec<MetaPreview> = if kind == "person" && media != "all" {
            items
                .into_iter()
                .filter(|item| item.content_type == media)
                .collect()
        } else {
            items
        };
        if shown.is_empty() {
            let empty = Label::new(Some(&t("لا عناوين.")));
            empty.add_css_class("muted");
            empty.set_margin_top(30);
            empty.set_halign(Align::Center);
            self.body.append(&empty);
            return;
        }
        let grid = FlowBox::new();
        grid.set_direction(crate::gtk_ui::i18n::text_direction());
        grid.set_selection_mode(gtk4::SelectionMode::None);
        grid.set_max_children_per_line(components::grid_columns(
            components::content_width(&self.root) - 64,
            components::poster_width(),
            14,
        ));
        // Equal columns filled by the cards: posters sit next to each other with just the grid
        // spacing between them (the web's `repeat(auto-fill, minmax(150px, 1fr))`).
        grid.set_homogeneous(true);
        grid.set_halign(Align::Fill);
        grid.set_valign(Align::Start);
        grid.set_row_spacing(18);
        grid.set_column_spacing(14);
        grid.set_margin_start(32);
        grid.set_margin_end(32);
        for item in shown {
            let card = components::meta_grid_card(&item, &self.on_open);
            let child = FlowBoxChild::new();
            child.set_child(Some(&card));
            child.set_focusable(false);
            grid.insert(&child, -1);
        }
        self.body.append(&grid);

        if kind != "person" && self.next.get().is_some() {
            // More pages exist: the spinner is the end-of-page sentinel that loads them.
            let spinner = Spinner::new();
            spinner.set_size_request(28, 28);
            spinner.set_halign(Align::Center);
            spinner.set_margin_top(18);
            spinner.set_margin_bottom(30);
            spinner.start();
            self.body.append(&spinner);
        }
    }
}

fn media_label(media: &str) -> String {
    match media {
        "all" => t("الكل"),
        "series" => t("مسلسلات"),
        _ => t("أفلام"),
    }
}

fn clear(container: &GtkBox) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}
