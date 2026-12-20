//! Search screen: results as Home-style rows, plus the full Discover browser when the field is
//! empty (the current web design has no Discover tab).

use crate::gtk_ui::i18n::t;
use crate::gtk_ui::components;
use crate::gtk_ui::util::run_blocking;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, DropDown, FlowBox, FlowBoxChild, Label, Orientation, PolicyType,
    ScrolledWindow, SearchEntry, Spinner,
};
use nuvio_app::services::discover;
use nuvio_app::AppCore;
use nuvio_core::catalog::MetaPreview;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

pub struct SearchScreen {
    pub root: GtkBox,
    core: Arc<AppCore>,
    on_open: Rc<dyn Fn(MetaPreview)>,
    entry: SearchEntry,
    body: GtkBox,
    generation: Rc<Cell<u64>>,
    sources: RefCell<Vec<discover::Source>>,
    discover_bar: GtkBox,
    type_filter: RefCell<Option<String>>,
    visible_sources: RefCell<Vec<discover::Source>>,
    context: RefCell<Option<Label>>,
    source_choice: RefCell<Option<DropDown>>,
    genre_choice: RefCell<Option<DropDown>>,
    grid: RefCell<Option<gtk4::Grid>>,
    columns: Cell<u32>,
    more_spinner: RefCell<Option<Spinner>>,
    discover_loading: Cell<bool>,
    skip: Cell<Option<u32>>,
    duplicates: Cell<u32>,
    shown: RefCell<HashSet<String>>,
    source_index: Cell<usize>,
    genre: RefCell<Option<String>>,
    history: RefCell<Vec<String>>,
    loaded: Cell<bool>,
    search_rx: RefCell<Option<std::sync::mpsc::Receiver<SearchMsg>>>,
    search_poll: RefCell<Option<gtk4::glib::SourceId>>,
    search_heading: RefCell<Option<Label>>,
    search_spinner: RefCell<Option<Spinner>>,
    search_sections: RefCell<Vec<(usize, String, GtkBox)>>,
    test_query: RefCell<Option<String>>,
}

enum SearchMsg {
    Part(nuvio_app::services::search::SearchPart),
    Done,
    Failed(String),
}

impl SearchScreen {
    pub fn new(core: Arc<AppCore>, on_open: Rc<dyn Fn(MetaPreview)>) -> Rc<Self> {
        let root = GtkBox::new(Orientation::Vertical, 0);
        root.set_direction(crate::gtk_ui::i18n::text_direction());

        let bar = GtkBox::new(Orientation::Horizontal, 10);
        bar.set_margin_top(20);
        bar.set_margin_start(32);
        bar.set_margin_end(32);
        let entry = SearchEntry::new();
        entry.set_placeholder_text(Some(&t("ابحث عن أفلام، مسلسلات…")));
        entry.set_hexpand(true);
        bar.append(&entry);
        root.append(&bar);

        let discover_bar = GtkBox::new(Orientation::Horizontal, 10);
        discover_bar.set_margin_top(10);
        discover_bar.set_margin_start(32);
        discover_bar.set_margin_end(32);
        discover_bar.set_direction(crate::gtk_ui::i18n::text_direction());
        root.append(&discover_bar);

        let body = GtkBox::new(Orientation::Vertical, 18);
        body.set_direction(crate::gtk_ui::i18n::text_direction());
        body.set_margin_top(12);
        let scroll = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .vexpand(true)
            .child(&body)
            .build();
        root.append(&scroll);

        let screen = Rc::new(Self {
            root,
            core: core.clone(),
            on_open,
            entry,
            body,
            generation: Rc::new(Cell::new(0)),
            sources: RefCell::new(Vec::new()),
            discover_bar,
            type_filter: RefCell::new(None),
            visible_sources: RefCell::new(Vec::new()),
            context: RefCell::new(None),
            source_choice: RefCell::new(None),
            genre_choice: RefCell::new(None),
            grid: RefCell::new(None),
            columns: Cell::new(1),
            more_spinner: RefCell::new(None),
            discover_loading: Cell::new(false),
            skip: Cell::new(None),
            duplicates: Cell::new(0),
            shown: RefCell::new(HashSet::new()),
            source_index: Cell::new(0),
            genre: RefCell::new(None),
            history: RefCell::new(load_history()),
            loaded: Cell::new(false),
            search_rx: RefCell::new(None),
            search_poll: RefCell::new(None),
            search_heading: RefCell::new(None),
            search_spinner: RefCell::new(None),
            search_sections: RefCell::new(Vec::new()),
            test_query: RefCell::new(
                std::env::var_os("NUVIO_GTK_TEST_SEARCH").map(|value| value.to_string_lossy().into_owned()),
            ),
        });

        {
            // Infinite scroll for Discover: reaching the end loads the next catalog page.
            let target = screen.clone();
            components::load_on_scroll(&scroll, 320.0, move || {
                if target.discover_loading.get() {
                    return;
                }
                let has_more = target
                    .more_spinner
                    .borrow()
                    .as_ref()
                    .is_some_and(|spinner| spinner.is_visible());
                if !has_more {
                    return;
                }
                target.load_discover(false);
            });
        }
        {
            let screen = screen.clone();
            let entry_widget = screen.entry.clone();
            let timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
            entry_widget.connect_search_changed(move |entry| {
                let text = entry.text().to_string();
                if let Some(id) = timer.borrow_mut().take() {
                    id.remove();
                }
                let screen = screen.clone();
                let timer_clear = timer.clone();
                let id = glib::timeout_add_local(std::time::Duration::from_millis(220), move || {
                    *timer_clear.borrow_mut() = None;
                    // The web asks for at least two letters; otherwise Discover is shown.
                    if text.trim().chars().count() < 2 {
                        screen.show_discover();
                    } else {
                        screen.search(text.trim().to_string());
                    }
                    glib::ControlFlow::Break
                });
                *timer.borrow_mut() = Some(id);
            });
        }
        screen
    }

    /// Loads Discover sources the first time the tab is opened (not at app start).
    pub fn ensure_loaded(self: &Rc<Self>) {
        if self.loaded.replace(true) {
            return;
        }
        self.load_sources(self.core.clone());
        // Test hook: apply the preset query like real typing (after Discover was shown).
        if let Some(query) = self.test_query.borrow_mut().take() {
            self.entry.set_text(&query);
        }
    }

    pub fn invalidate(&self) {
        self.loaded.set(false);
    }

    /// Ctrl+K lands in the field with its text selected, ready to replace.
    pub fn focus_entry(&self) {
        self.entry.grab_focus();
        self.entry.select_region(0, -1);
    }

    fn load_sources(self: &Rc<Self>, core: Arc<AppCore>) {
        let screen = self.clone();
        run_blocking(
            "nuvio-discover-sources",
            move || core.runtime.block_on(core.addons.loaded()),
            move |loaded| match loaded {
                Ok(loaded) => {
                    let sources = discover::sources(&loaded.manifests);
                    *screen.sources.borrow_mut() = sources;
                    screen.build_discover_bar();
                    screen.show_discover();
                }
                Err(error) => screen.message(&crate::gtk_ui::i18n::t_fmt("تعذّر تحميل الكتالوجات: {}", &[format!("{}", error)])),
            },
        );
    }

    fn build_discover_bar(self: &Rc<Self>) {
        while let Some(child) = self.discover_bar.first_child() {
            self.discover_bar.remove(&child);
        }
        *self.source_choice.borrow_mut() = None;
        *self.genre_choice.borrow_mut() = None;
        let all = self.sources.borrow().clone();
        if all.is_empty() {
            *self.visible_sources.borrow_mut() = Vec::new();
            return;
        }

        // Media type first, exactly as the web: Filmes / Séries / Anime / Todos.
        let current = self
            .type_filter
            .borrow()
            .clone()
            .unwrap_or_else(|| "all".into());
        let mut types: Vec<String> = Vec::new();
        for preferred in ["movie", "series", "anime", "all"] {
            if preferred == "all"
                || all
                    .iter()
                    .any(|source| source.content_type.eq_ignore_ascii_case(preferred))
            {
                types.push(preferred.to_string());
            }
        }
        for source in &all {
            let kind = source.content_type.to_ascii_lowercase();
            if !kind.is_empty() && !types.iter().any(|known| known.eq_ignore_ascii_case(&kind)) {
                types.push(kind);
            }
        }
        let labels: Vec<String> = types.iter().map(|kind| type_label(kind)).collect();
        let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        let type_drop = DropDown::from_strings(&label_refs);
        let selected = types
            .iter()
            .position(|kind| kind.eq_ignore_ascii_case(&current))
            .unwrap_or(0);
        type_drop.set_selected(selected as u32);
        {
            let screen = self.clone();
            let values = types.clone();
            type_drop.connect_selected_notify(move |drop| {
                let value = values
                    .get(drop.selected() as usize)
                    .cloned()
                    .unwrap_or_else(|| "all".into());
                *screen.type_filter.borrow_mut() = Some(value);
                screen.build_discover_bar();
                screen.load_discover(true);
            });
        }
        self.discover_bar.append(&type_drop);

        // Catalogs of the selected type (anime also matches catalogs named "anime").
        let mut visible: Vec<discover::Source> = all
            .into_iter()
            .filter(|source| {
                current == "all"
                    || source.content_type.eq_ignore_ascii_case(&current)
                    || (current == "anime"
                        && (source.content_type.eq_ignore_ascii_case("anime")
                            || source.catalog_name.to_lowercase().contains("anime")))
            })
            .collect();
        if visible.is_empty() {
            visible = self.sources.borrow().clone();
        }
        self.source_index.set(0);
        *self.genre.borrow_mut() = None;
        *self.visible_sources.borrow_mut() = visible.clone();

        let names: Vec<String> = visible
            .iter()
            .map(|source| format!("{} — {}", source.addon_name, source.catalog_name))
            .collect();
        let names_ref: Vec<&str> = names.iter().map(String::as_str).collect();
        let source_drop = DropDown::from_strings(&names_ref);
        source_drop.set_hexpand(true);
        {
            let screen = self.clone();
            let visible = visible.clone();
            source_drop.connect_selected_notify(move |drop| {
                let index = drop.selected() as usize;
                screen.source_index.set(index);
                *screen.genre.borrow_mut() = None;
                if let Some(source) = visible.get(index) {
                    screen.rebuild_genre(source);
                }
                screen.update_context();
                screen.load_discover(true);
            });
        }
        self.discover_bar.append(&source_drop);
        *self.source_choice.borrow_mut() = Some(source_drop);
        if let Some(source) = visible.first() {
            self.rebuild_genre(source);
        }
        self.update_context();
    }

    fn rebuild_genre(self: &Rc<Self>, source: &discover::Source) {
        if let Some(current) = self.genre_choice.borrow_mut().take() {
            self.discover_bar.remove(&current);
        }
        let mut genres = vec![t("كل التصنيفات")];
        genres.extend(source.genre_options.iter().cloned());
        let has_genres = genres.len() > 1;
        if !has_genres {
            return;
        }
        let genre_ref: Vec<&str> = genres.iter().map(String::as_str).collect();
        let genre_drop = DropDown::from_strings(&genre_ref);
        {
            let screen = self.clone();
            let values = genres.clone();
            genre_drop.connect_selected_notify(move |drop| {
                let selected = drop.selected() as usize;
                *screen.genre.borrow_mut() = if selected == 0 {
                    None
                } else {
                    values.get(selected).cloned()
                };
                screen.update_context();
                screen.load_discover(true);
            });
        }
        self.discover_bar.append(&genre_drop);
        *self.genre_choice.borrow_mut() = Some(genre_drop);
    }

    fn update_context(&self) {
        let label = self.context.borrow().as_ref().cloned();
        let Some(label) = label else {
            return;
        };
        let sources = self.visible_sources.borrow();
        let Some(source) = sources.get(self.source_index.get()) else {
            label.set_text("");
            return;
        };
        let genre = self.genre.borrow().clone().unwrap_or_default();
        let mut text = format!("{} · {}", source.addon_name, source.catalog_name);
        if !genre.is_empty() {
            text.push_str(&format!(" · {genre}"));
        }
        label.set_text(&text);
    }

    fn show_discover(self: &Rc<Self>) {
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        self.discover_bar.set_visible(true);
        clear(&self.body);
        if self.sources.borrow().is_empty() {
            self.message(&t("لا توجد كتالوجات قابلة للاستكشاف. أضف إضافة من الإعدادات."));
            return;
        }
        let heading = Label::new(Some(&t("اكتشف")));
        heading.add_css_class("discover-title");
        heading.set_xalign(crate::gtk_ui::i18n::start_align());
        heading.set_halign(gtk4::Align::Fill);
        heading.set_margin_start(32);
        heading.set_margin_end(32);
        self.body.append(&heading);

        let context = Label::new(None);
        context.add_css_class("discover-context");
        context.add_css_class("muted");
        context.set_xalign(crate::gtk_ui::i18n::start_align());
        context.set_halign(gtk4::Align::Fill);
        context.set_margin_start(32);
        context.set_margin_end(32);
        self.body.append(&context);
        *self.context.borrow_mut() = Some(context);
        self.update_context();

        let grid = components::poster_grid(14, 18);
        grid.set_margin_start(32);
        grid.set_margin_end(32);
        self.columns.set(components::grid_columns(
            components::content_width(&self.root) - 64,
            components::poster_width(),
            14,
        ));
        *self.grid.borrow_mut() = Some(grid.clone());
        self.body.append(&grid);

        let spinner = Spinner::new();
        spinner.set_size_request(28, 28);
        spinner.set_halign(Align::Center);
        spinner.set_margin_bottom(24);
        spinner.set_visible(false);
        self.body.append(&spinner);
        *self.more_spinner.borrow_mut() = Some(spinner);

        self.skip.set(None);
        self.duplicates.set(0);
        self.shown.borrow_mut().clear();
        self.discover_loading.set(false);
        self.load_discover(true);
        self.append_history();
    }

    fn load_discover(self: &Rc<Self>, reset: bool) {
        if reset {
            // Another catalog/genre/refresh: the page in flight belongs to the old query.
            self.discover_loading.set(false);
            self.generation.set(self.generation.get() + 1);
        }
        if self.discover_loading.replace(true) {
            return;
        }
        let sources = self.visible_sources.borrow();
        let Some(source) = sources.get(self.source_index.get().min(sources.len().saturating_sub(1))) else {
            return;
        };
        let key = source.key.clone();
        let supports = source.supports_pagination;
        let skip = if reset { None } else { self.skip.get() };
        let genre = self.genre.borrow().clone();
        let duplicate_pages = if reset { 0 } else { self.duplicates.get() };
        let existing: Vec<String> = self.shown.borrow().iter().cloned().collect();
        drop(sources);

        let generation = self.generation.get();
        let core = self.core.clone();
        let screen = self.clone();
        if let Some(spinner) = self.more_spinner.borrow().as_ref() {
            spinner.set_visible(true);
        }
        run_blocking(
            "nuvio-discover-page",
            move || {
                core.runtime.block_on(nuvio_app::api::catalog_page(
                    &core,
                    &key,
                    skip,
                    genre.as_deref(),
                ))
            },
            move |result| {
                if screen.generation.get() != generation {
                    return;
                }
                screen.discover_loading.set(false);
                match result {
                    Ok(page) => {
                        let next = discover::page(
                            supports,
                            skip.unwrap_or(0),
                            reset,
                            &existing,
                            duplicate_pages,
                            page,
                        );
                        screen.skip.set(next.next_skip);
                        screen.duplicates.set(next.duplicate_pages);
                        let grid = screen.grid.borrow().clone();
                        if let Some(grid) = grid {
                            for item in next.items {
                                let stable = item.stable_key();
                                if !screen.shown.borrow_mut().insert(stable) {
                                    continue;
                                }
                                let card = components::meta_grid_card(&item, &screen.on_open);
                                components::grid_append(&grid, &card, screen.columns.get());
                            }
                        }
                        if let Some(spinner) = screen.more_spinner.borrow().as_ref() {
                            spinner.set_visible(next.next_skip.is_some());
                        }
                        if reset && screen.shown.borrow().is_empty() {
                            screen.message(&t("لا توجد عناصر في هذا الكتالوج."));
                        }
                    }
                    Err(error) => {
                        if let Some(spinner) = screen.more_spinner.borrow().as_ref() {
                            spinner.set_visible(false);
                        }
                        screen.message(&crate::gtk_ui::i18n::t_fmt("تعذّر تحميل الكتالوج: {}", &[format!("{}", error)]));
                    }
                }
            },
        );
    }

    fn search(self: &Rc<Self>, query: String) {
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        self.discover_bar.set_visible(false);
        if let Some(spinner) = self.more_spinner.borrow().as_ref() {
            spinner.set_visible(false);
        }
        clear(&self.body);
        {
            let mut history = self.history.borrow_mut();
            history.retain(|item| item != &query);
            history.insert(0, query.clone());
            history.truncate(12);
        }
        save_history(&self.history.borrow());
        let heading = Label::new(Some(&crate::gtk_ui::i18n::t_fmt("نتائج «{}»", &[format!("{}", query)])));
        heading.add_css_class("screen-title");
        heading.set_xalign(crate::gtk_ui::i18n::start_align());
        heading.set_halign(gtk4::Align::Fill);
        heading.set_margin_start(32);
        heading.set_margin_end(32);
        self.body.append(&heading);
        *self.search_heading.borrow_mut() = Some(heading);
        self.search_sections.borrow_mut().clear();
        let spinner = Spinner::new();
        spinner.set_size_request(36, 36);
        spinner.start();
        spinner.set_margin_top(40);
        self.body.append(&spinner);
        *self.search_spinner.borrow_mut() = Some(spinner);

        // Streamed search (like the web `search-part` events): sections land as their
        // addons answer; a worker thread forwards them through a channel the GTK poll
        // drains. New keystrokes replace the receiver, dropping the old search.
        if let Some(id) = self.search_poll.borrow_mut().take() {
            id.remove();
        }
        let (tx, rx) = std::sync::mpsc::channel::<SearchMsg>();
        *self.search_rx.borrow_mut() = Some(rx);
        let core = self.core.clone();
        let core_async = core.clone();
        let query = query.clone();
        std::thread::spawn(move || {
            core.runtime.block_on(async move {
                let core = &core_async;
                let run = async {
                    let loaded = core.addons.loaded().await?;
                    let disabled = core
                        .app_store
                        .profile_settings(loaded.profile)
                        .map(|settings| settings.search.disabled_addons)
                        .unwrap_or_default();
                    let manifests =
                        nuvio_app::services::search::searched(&loaded.manifests, &disabled);
                    let tx_emit = tx.clone();
                    nuvio_app::services::search::search_streamed(
                        &core.addons.client,
                        &manifests,
                        &query,
                        generation,
                        move |part| {
                            let _ = tx_emit.send(SearchMsg::Part(part));
                        },
                    )
                    .await;
                    Ok::<(), String>(())
                };
                match run.await {
                    Ok(()) => {
                        let _ = tx.send(SearchMsg::Done);
                    }
                    Err(error) => {
                        let _ = tx.send(SearchMsg::Failed(error));
                    }
                }
            });
        });
        let screen = self.clone();
        let source = gtk4::glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
            screen.drain_search_parts()
        });
        *self.search_poll.borrow_mut() = Some(source);
    }

    fn drain_search_parts(self: &Rc<Self>) -> gtk4::glib::ControlFlow {
        let generation = self.generation.get();
        let messages: Vec<SearchMsg> = {
            let guard = self.search_rx.borrow();
            match guard.as_ref() {
                Some(rx) => {
                    let mut out = Vec::new();
                    loop {
                        match rx.try_recv() {
                            Ok(message) => out.push(message),
                            Err(_) => break,
                        }
                    }
                    out
                }
                None => Vec::new(),
            }
        };
        let mut finished = false;
        for message in messages {
            match message {
                SearchMsg::Part(part) => {
                    if part.request_id != generation || part.section.items.is_empty() {
                        continue;
                    }
                    let mut items = part.section.items.clone();
                    nuvio_app::api::apply_custom_posters(&self.core, &mut items, "search");
                    let cards = items
                        .iter()
                        .map(|item| components::meta_card(item, &self.on_open))
                        .collect();
                    let widget = components::catalog_row(
                        &part.section.title,
                        &part.section.addon_name,
                        cards,
                        None,
                    );
                    self.insert_search_section(widget, part.order, &part.section.key);
                }
                SearchMsg::Done => {
                    finished = true;
                    if self.search_sections.borrow().is_empty() {
                        self.message(&t("لا توجد نتائج."));
                    }
                }
                SearchMsg::Failed(error) => {
                    finished = true;
                    self.message(&crate::gtk_ui::i18n::t_fmt("تعذّر البحث: {}", &[format!("{}", error)]));
                }
            }
        }
        if finished {
            if let Some(spinner) = self.search_spinner.borrow_mut().take() {
                spinner.set_visible(false);
                if spinner.parent().is_some_and(|parent| parent == self.body) {
                    self.body.remove(&spinner);
                }
            }
            *self.search_rx.borrow_mut() = None;
            *self.search_poll.borrow_mut() = None;
            return gtk4::glib::ControlFlow::Break;
        }
        gtk4::glib::ControlFlow::Continue
    }

    fn insert_search_section(&self, widget: GtkBox, order: usize, key: &str) {
        let predecessor = {
            let sections = self.search_sections.borrow();
            sections
                .iter()
                .filter(|(existing, _, _)| *existing < order)
                .max_by_key(|(existing, _, _)| *existing)
                .map(|(_, _, widget)| widget.clone())
        };
        self.search_sections
            .borrow_mut()
            .push((order, key.to_string(), widget.clone()));
        match predecessor {
            Some(predecessor) if predecessor.parent().is_some_and(|parent| parent == self.body) => {
                self.body.insert_child_after(&widget, Some(&predecessor));
            }
            Some(_) => {
                self.body.append(&widget);
            }
            None => match self.search_heading.borrow().clone() {
                Some(heading) if heading.parent().is_some_and(|parent| parent == self.body) => {
                    self.body.insert_child_after(&widget, Some(&heading));
                }
                _ => {
                    self.body.append(&widget);
                }
            },
        }
    }

    /// Recent searches, exactly the web `search-history` block below Discover.
    fn append_history(self: &Rc<Self>) {
        let history = self.history.borrow().clone();
        let block = GtkBox::new(Orientation::Vertical, 10);
        block.add_css_class("search-history");
        block.set_direction(crate::gtk_ui::i18n::text_direction());
        block.set_margin_start(32);
        block.set_margin_end(32);
        block.set_margin_top(10);
        if history.is_empty() {
            let hint = Label::new(Some(&t("اكتب حرفين على الأقل.")));
            hint.add_css_class("muted");
            hint.set_xalign(crate::gtk_ui::i18n::start_align());
            block.append(&hint);
            self.body.append(&block);
            return;
        }

        let header = GtkBox::new(Orientation::Horizontal, 8);
        header.set_direction(crate::gtk_ui::i18n::text_direction());
        let title = Label::new(Some(&t("عمليات البحث الأخيرة")));
        title.add_css_class("search-history-head");
        title.set_hexpand(true);
        title.set_xalign(crate::gtk_ui::i18n::start_align());
        header.append(&title);
        let clear = Button::with_label(&t("مسح السجل"));
        clear.add_css_class("link");
        {
            let screen = self.clone();
            clear.connect_clicked(move |_| {
                screen.history.borrow_mut().clear();
                save_history(&screen.history.borrow());
                screen.show_discover();
            });
        }
        header.append(&clear);
        block.append(&header);

        let strip = FlowBox::new();
        strip.set_direction(crate::gtk_ui::i18n::text_direction());
        strip.set_selection_mode(gtk4::SelectionMode::None);
        strip.set_max_children_per_line(8);
        strip.set_homogeneous(false);
        strip.set_valign(Align::Start);
        strip.set_row_spacing(8);
        strip.set_column_spacing(8);
        strip.set_halign(Align::Start);
        for term in history {
            let chip = GtkBox::new(Orientation::Horizontal, 0);
            chip.add_css_class("history-chip");
            let open = Button::with_label(&format!("🕘 {term}"));
            open.add_css_class("history-term");
            {
                let screen = self.clone();
                let term = term.clone();
                open.connect_clicked(move |_| {
                    screen.entry.set_text(&term);
                    screen.entry.set_position(-1);
                    screen.entry.grab_focus();
                });
            }
            let remove = Button::with_label("×");
            remove.add_css_class("history-remove");
            {
                let screen = self.clone();
                let term = term.clone();
                remove.connect_clicked(move |_| {
                    screen.history.borrow_mut().retain(|item| item != &term);
                    save_history(&screen.history.borrow());
                    screen.show_discover();
                });
            }
            chip.append(&open);
            chip.append(&remove);
            let child = FlowBoxChild::new();
            child.set_child(Some(&chip));
            child.set_focusable(false);
            strip.insert(&child, -1);
        }
        block.append(&strip);
        self.body.append(&block);
    }

    fn message(self: &Rc<Self>, text: &str) {
        clear(&self.body);
        let label = Label::new(Some(text));
        label.add_css_class("muted");
        label.set_wrap(true);
        label.set_margin_top(60);
        label.set_margin_start(32);
        label.set_margin_end(32);
        label.set_halign(Align::Center);
        self.body.append(&label);
    }
}

fn type_label(kind: &str) -> String {
    match kind.to_ascii_lowercase().as_str() {
        "movie" => t("أفلام"),
        "series" => t("مسلسلات"),
        "anime" => t("أنمي"),
        "all" => t("الكل"),
        other => other.to_string(),
    }
}

fn history_file() -> Option<std::path::PathBuf> {
    nuvio_store::nextgen::default_app_dir()
        .ok()
        .map(|dir| dir.join("search-history.json"))
}

fn load_history() -> Vec<String> {
    let Some(path) = history_file() else {
        return Vec::new();
    };
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<String>>(&bytes).ok())
        .unwrap_or_default()
        .into_iter()
        .take(12)
        .collect()
}

fn save_history(items: &[String]) {
    let Some(path) = history_file() else {
        return;
    };
    if let Ok(json) = serde_json::to_vec(items) {
        let _ = std::fs::write(path, json);
    }
}

fn clear(container: &GtkBox) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}
