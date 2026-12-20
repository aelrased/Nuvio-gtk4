//! Title details: artwork, metadata, favorite, seasons/episodes and the play action.

use crate::gtk_ui::components;
use crate::gtk_ui::i18n::t;
use crate::gtk_ui::image_loader;
use crate::gtk_ui::util::run_blocking;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, ContentFit, DropDown, FlowBox, Label, Orientation, Overlay,
    Picture, PolicyType, ScrolledWindow, Spinner,
};
use nuvio_app::AppCore;
use nuvio_app::services::meta::Details;
use nuvio_core::catalog::MetaPreview;
use nuvio_core::meta::{MetaDetails, MetaVideo};
use nuvio_store::library::{LibraryItem, PlaybackItem, WatchedItem, watched_key};
use nuvio_store::settings::ProfileSettings;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

struct Payload {
    details: Details,
    ratings: Vec<nuvio_app::services::mdblist::Rating>,
    parental: Option<nuvio_app::services::parental::Guide>,
    similar: Vec<MetaPreview>,
}

pub struct DetailsScreen {
    pub root: ScrolledWindow,
    body: GtkBox,
    core: Arc<AppCore>,
    on_back: Rc<dyn Fn()>,
    on_play: Rc<dyn Fn(PlaybackItem)>,
    on_open: Rc<dyn Fn(MetaPreview)>,
    on_trailer: Rc<dyn Fn(String)>,
    on_entity: Rc<dyn Fn(&str, i64, &str)>,
    generation: Rc<Cell<u64>>,
    meta: RefCell<Option<MetaDetails>>,
    episodes: RefCell<Option<GtkBox>>,
    last_args: RefCell<Option<(String, String)>>,
}

impl DetailsScreen {
    pub fn new(
        core: Arc<AppCore>,
        on_back: Rc<dyn Fn()>,
        on_play: Rc<dyn Fn(PlaybackItem)>,
        on_open: Rc<dyn Fn(MetaPreview)>,
        on_trailer: Rc<dyn Fn(String)>,
        on_entity: Rc<dyn Fn(&str, i64, &str)>,
    ) -> Rc<Self> {
        let body = GtkBox::new(Orientation::Vertical, 0);
        body.set_direction(crate::gtk_ui::i18n::text_direction());
        body.add_css_class("details-body");
        body.set_margin_bottom(40);
        let root = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .child(&body)
            .build();
        root.set_direction(crate::gtk_ui::i18n::text_direction());
        root.set_hexpand(true);
        root.set_vexpand(true);
        Rc::new(Self {
            root,
            body,
            core,
            on_back,
            on_play,
            on_open,
            on_trailer,
            on_entity,
            generation: Rc::new(Cell::new(0)),
            meta: RefCell::new(None),
            episodes: RefCell::new(None),
            last_args: RefCell::new(None),
        })
    }

    /// The title this page is showing (Back restores it from the history stack).
    pub fn open_args(&self) -> Option<(String, String)> {
        self.last_args.borrow().clone()
    }

    pub fn open(self: &Rc<Self>, content_type: &str, id: &str) {
        *self.last_args.borrow_mut() = Some((content_type.to_string(), id.to_string()));
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        clear(&self.body);
        *self.meta.borrow_mut() = None;
        *self.episodes.borrow_mut() = None;

        let loading = GtkBox::new(Orientation::Vertical, 12);
        loading.set_valign(Align::Center);
        loading.set_halign(Align::Center);
        loading.set_vexpand(true);
        let spinner = Spinner::new();
        spinner.set_size_request(42, 42);
        spinner.start();
        let label = Label::new(Some(&t("جارٍ تحميل التفاصيل…")));
        label.add_css_class("muted");
        loading.append(&spinner);
        loading.append(&label);
        self.body.append(&loading);

        let core = self.core.clone();
        let (content_type, id) = (content_type.to_string(), id.to_string());
        let screen = self.clone();
        run_blocking(
            "nuvio-details",
            move || {
                core.runtime.block_on(async {
                    let details = nuvio_app::api::details(&core, &content_type, &id).await?;
                    let profile = core.active_profile();
                    let is_series = details.meta.content_type != "movie";
                    let imdb = details.meta.id.clone();
                    let ratings = nuvio_app::services::mdblist::ratings(
                        &core.app_store,
                        profile,
                        &imdb,
                        is_series,
                    )
                    .await;
                    // Content warnings are disabled: nothing is fetched or shown.
                    let parental = None;
                    let similar = match nuvio_app::services::tmdb::access(&core.app_store, profile)
                    {
                        Some(access) => {
                            nuvio_app::services::tmdb::more_like_this(
                                &core.client,
                                &access,
                                &details.meta.content_type,
                                &details.meta.id,
                            )
                            .await
                        }
                        None => Vec::new(),
                    };
                    Ok::<Payload, String>(Payload {
                        details,
                        ratings,
                        parental,
                        similar,
                    })
                })
            },
            move |result| {
                if screen.generation.get() != generation {
                    return;
                }
                screen.render(result);
            },
        );
    }

    fn render(self: &Rc<Self>, result: Result<Payload, String>) {
        clear(&self.body);
        let payload = match result {
            Ok(payload) => payload,
            Err(error) => {
                let box_ = GtkBox::new(Orientation::Vertical, 10);
                box_.set_valign(Align::Center);
                box_.set_halign(Align::Center);
                box_.set_vexpand(true);
                let title = Label::new(Some(&t("تعذّر تحميل التفاصيل")));
                title.add_css_class("screen-title");
                let message = Label::new(Some(&crate::gtk_ui::i18n::localize(&error)));
                message.add_css_class("muted");
                message.set_wrap(true);
                message.set_max_width_chars(70);
                let back = components::back_button({
                    let on_back = self.on_back.clone();
                    move || on_back()
                });
                box_.append(&title);
                box_.append(&message);
                box_.append(&back);
                self.body.append(&box_);
                return;
            }
        };
        *self.meta.borrow_mut() = Some(payload.details.meta.clone());
        let meta = payload.details.meta.clone();
        let profile = self.core.active_profile();
        let settings = self
            .core
            .app_store
            .profile_settings(profile)
            .unwrap_or_default();
        let screen_settings = settings.meta_screen.clone();
        self.body.append(&self.header(
            &meta,
            &payload.ratings,
            payload.details.trailer.clone(),
            &settings,
        ));

        let mut sections: BTreeMap<String, GtkBox> = BTreeMap::new();
        sections.insert("overview".into(), self.overview_section(&meta));
        sections.insert("cast".into(), self.cast_section(&meta));
        sections.insert(
            "details".into(),
            self.details_section(&meta, payload.parental.as_ref()),
        );
        sections.insert("production".into(), self.production_section(&meta));
        if let Some(trailer) = &payload.details.trailer {
            sections.insert("trailers".into(), self.trailer_section(trailer.key.clone()));
        }
        if meta.content_type != "movie" && !payload.details.seasons.is_empty() {
            sections.insert(
                "episodes".into(),
                self.seasons(&meta, &payload.details.seasons),
            );
        }
        if !payload.similar.is_empty() {
            let cards = payload
                .similar
                .iter()
                .map(|item| components::meta_card(item, &self.on_open))
                .collect();
            sections.insert(
                "moreLikeThis".into(),
                components::section(&t("مشابه"), cards),
            );
        }

        let mut ordered: Vec<_> = screen_settings.sections.iter().collect();
        ordered.sort_by_key(|section| section.order);
        for section in ordered {
            if !section.enabled {
                continue;
            }
            if let Some(widget) = sections.remove(&section.key) {
                self.body.append(&widget);
            }
        }
    }

    fn is_watched(&self, meta: &MetaDetails, season: Option<i32>, episode: Option<i32>) -> bool {
        let key = watched_key(&meta.content_type, &meta.id, season, episode);
        self.core
            .app_store
            .watched(self.core.active_profile())
            .map(|items| items.iter().any(|item| item.key() == key))
            .unwrap_or(false)
    }

    fn toggle_watched(
        &self,
        meta: &MetaDetails,
        season: Option<i32>,
        episode: Option<i32>,
    ) -> bool {
        let item = WatchedItem {
            id: meta.id.clone(),
            content_type: meta.content_type.clone(),
            name: meta.name.clone(),
            poster: meta.poster.clone(),
            release_info: meta.release_info.clone(),
            season,
            episode,
            video_id: meta.default_video_id.clone(),
            marked_at_epoch_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as i64,
        };
        self.core
            .app_store
            .toggle_watched(self.core.active_profile(), item)
            .unwrap_or(false)
    }

    fn overview_section(&self, meta: &MetaDetails) -> GtkBox {
        let block = GtkBox::new(Orientation::Vertical, 8);
        block.set_direction(crate::gtk_ui::i18n::text_direction());
        block.set_margin_start(32);
        block.set_margin_end(32);
        if !meta.genres.is_empty() {
            let genres = Label::new(Some(&meta.genres.join("  ·  ")));
            genres.add_css_class("details-genres");
            genres.set_xalign(crate::gtk_ui::i18n::start_align());
            genres.set_halign(Align::Fill);
            genres.set_wrap(true);
            block.append(&genres);
        }
        block
    }

    fn cast_section(&self, meta: &MetaDetails) -> GtkBox {
        let block = GtkBox::new(Orientation::Vertical, 6);
        block.set_direction(crate::gtk_ui::i18n::text_direction());
        block.set_margin_start(32);
        block.set_margin_end(32);
        if meta.cast.is_empty() {
            return block;
        }
        let heading = Label::new(Some(&t("طاقم التمثيل")));
        heading.add_css_class("row-title");
        heading.set_xalign(crate::gtk_ui::i18n::start_align());
        heading.set_halign(Align::Fill);
        block.append(&heading);

        // Web `.cast`: a horizontal strip of 96 px person cards with a round photo.
        let strip = GtkBox::new(Orientation::Horizontal, 14);
        strip.set_direction(crate::gtk_ui::i18n::text_direction());
        for person in meta.cast.iter().take(20) {
            let card = GtkBox::new(Orientation::Vertical, 4);
            card.set_direction(crate::gtk_ui::i18n::text_direction());
            card.add_css_class("cast-card");
            card.set_size_request(crate::gtk_ui::px(96), -1);
            let photo = crate::gtk_ui::artwork::ArtworkWidget::new(
                crate::gtk_ui::px(80),
                crate::gtk_ui::px(80),
                40.0,
            );
            photo.set_halign(Align::Center);
            if let Some(url) = person.photo.as_deref().filter(|url| !url.trim().is_empty()) {
                let target = photo.clone();
                image_loader::load_texture_async(url, move |texture| target.set_texture(texture));
            }
            card.append(&photo);
            let name = Label::new(Some(&person.name));
            name.add_css_class("cast-name");
            name.set_xalign(0.5);
            name.set_halign(Align::Center);
            name.set_wrap(true);
            name.set_max_width_chars(14);
            card.append(&name);
            if let Some(role) = person.role.as_deref().filter(|value| !value.is_empty()) {
                let role = Label::new(Some(role));
                role.add_css_class("cast-role");
                role.set_xalign(0.5);
                role.set_halign(Align::Center);
                role.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                role.set_max_width_chars(14);
                card.append(&role);
            }
            if let Some(id) = person.tmdb_id {
                let button = Button::new();
                button.add_css_class("cast-button");
                button.set_child(Some(&card));
                let on_entity = self.on_entity.clone();
                let name = person.name.clone();
                button.set_tooltip_text(Some(&crate::gtk_ui::i18n::t_fmt(
                    "عرض أعمال {}",
                    &[format!("{}", person.name)],
                )));
                button.connect_clicked(move |_| on_entity("person", id, &name));
                strip.append(&button);
            } else {
                strip.append(&card);
            }
        }
        let scroll = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::External)
            .vscrollbar_policy(PolicyType::Never)
            .propagate_natural_height(true)
            .child(&strip)
            .build();
        scroll.add_css_class("cast-scroll");
        crate::gtk_ui::components::drag_to_scroll(&scroll, &strip);
        block.append(&scroll);
        block
    }

    fn details_section(
        &self,
        meta: &MetaDetails,
        parental: Option<&nuvio_app::services::parental::Guide>,
    ) -> GtkBox {
        let block = GtkBox::new(Orientation::Vertical, 8);
        block.set_direction(crate::gtk_ui::i18n::text_direction());
        block.set_margin_start(32);
        block.set_margin_end(32);
        let mut pieces: Vec<(String, String)> = Vec::new();
        if !meta.director.is_empty() {
            pieces.push((t("الإخراج"), meta.director.join(&t("، "))));
        }
        if !meta.writer.is_empty() {
            pieces.push((t("الكتابة"), meta.writer.join(&t("، "))));
        }
        for (label, value) in [
            (t("البلد"), meta.country.as_deref()),
            (t("اللغة"), meta.language.as_deref()),
            (t("الجوائز"), meta.awards.as_deref()),
            (t("الحالة"), meta.status.as_deref()),
            (t("المدة"), meta.runtime.as_deref()),
            (t("تاريخ الإصدار"), meta.release_info.as_deref()),
        ] {
            if let Some(value) = value.filter(|text| !text.is_empty()) {
                pieces.push((label.into(), value.to_string()));
            }
        }
        if !pieces.is_empty() {
            let heading = Label::new(Some(&t("تفاصيل إضافية")));
            heading.add_css_class("row-title");
            heading.set_xalign(crate::gtk_ui::i18n::start_align());
            heading.set_halign(Align::Fill);
            block.append(&heading);
            for (label, value) in pieces {
                let line = Label::new(Some(&format!("{label}: {value}")));
                line.set_xalign(crate::gtk_ui::i18n::start_align());
                line.set_halign(Align::Fill);
                line.set_wrap(true);
                line.add_css_class("muted");
                block.append(&line);
            }
        }
        if let Some(guide) = parental {
            let warnings = guide.warnings();
            if !warnings.is_empty() {
                let heading = Label::new(Some(&t("دليل الوالدين")));
                heading.add_css_class("row-title");
                heading.set_xalign(crate::gtk_ui::i18n::start_align());
                heading.set_halign(Align::Fill);
                block.append(&heading);
                for (label, severity) in warnings {
                    let name = match label {
                        "nudity" => t("عُري"),
                        "violence" => t("عنف"),
                        "profanity" => t("ألفاظ نابية"),
                        "alcohol" => t("كحول/مخدرات"),
                        "frightening" => t("مشاهد مرعبة"),
                        other => other.to_string(),
                    };
                    let severity = match severity {
                        "none" => t("لا شيء"),
                        "mild" => t("خفيف"),
                        "moderate" => t("متوسط"),
                        "severe" => t("شديد"),
                        other => other.to_string(),
                    };
                    let line = Label::new(Some(&format!("{name}: {severity}")));
                    line.add_css_class("muted");
                    line.set_xalign(crate::gtk_ui::i18n::start_align());
                    line.set_halign(Align::Fill);
                    block.append(&line);
                }
            }
        }
        block
    }

    fn production_section(&self, meta: &MetaDetails) -> GtkBox {
        let block = GtkBox::new(Orientation::Vertical, 6);
        block.set_direction(crate::gtk_ui::i18n::text_direction());
        block.set_margin_start(32);
        block.set_margin_end(32);
        if meta.companies.is_empty() && meta.networks.is_empty() {
            return block;
        }
        let heading = Label::new(Some(&t("الإنتاج")));
        heading.add_css_class("row-title");
        heading.set_xalign(crate::gtk_ui::i18n::start_align());
        heading.set_halign(Align::Fill);
        block.append(&heading);
        for (caption, entries, kind) in [
            (t("استوديوهات"), &meta.companies, "company"),
            (t("القنوات"), &meta.networks, "network"),
        ] {
            if entries.is_empty() {
                continue;
            }
            let label = Label::new(Some(&caption));
            label.add_css_class("muted");
            label.add_css_class("small");
            label.set_xalign(crate::gtk_ui::i18n::start_align());
            label.set_halign(Align::Fill);
            label.set_margin_top(6);
            block.append(&label);
            let row = FlowBox::new();
            row.set_direction(crate::gtk_ui::i18n::text_direction());
            row.set_selection_mode(gtk4::SelectionMode::None);
            // Natural widths: a studio pill is as wide as its logo, not a column of the grid.
            row.set_homogeneous(false);
            row.set_halign(Align::Start);
            row.set_max_children_per_line(8);
            row.set_row_spacing(6);
            row.set_column_spacing(6);
            for company in entries {
                let widget = company_logo(self, company, kind);
                let child = gtk4::FlowBoxChild::new();
                child.set_child(Some(&widget));
                child.set_focusable(false);
                row.insert(&child, -1);
            }
            block.append(&row);
        }
        block
    }

    fn trailer_section(&self, key: String) -> GtkBox {
        let block = GtkBox::new(Orientation::Vertical, 6);
        block.set_direction(crate::gtk_ui::i18n::text_direction());
        block.set_margin_start(32);
        block.set_margin_end(32);
        let button = Button::with_label(&t("▶ تشغيل التريلر"));
        button.add_css_class("secondary");
        button.set_halign(Align::Start);
        let on_trailer = self.on_trailer.clone();
        button.connect_clicked(move |_| on_trailer(key.clone()));
        block.append(&button);
        block
    }

    fn header(
        self: &Rc<Self>,
        meta: &MetaDetails,
        ratings: &[nuvio_app::services::mdblist::Rating],
        trailer: Option<nuvio_core::meta::MetaTrailer>,
        settings: &ProfileSettings,
    ) -> Overlay {
        let overlay = Overlay::new();
        overlay.set_size_request(-1, 470);
        overlay.add_css_class("details-hero");
        match settings.meta_screen.background_mode.as_str() {
            "normal" => overlay.add_css_class("details-bg-normal"),
            "cinematic" => overlay.add_css_class("details-bg-cinematic"),
            _ => overlay.add_css_class("details-bg-dominant"),
        }
        let picture = Picture::new();
        picture.set_content_fit(ContentFit::Cover);
        picture.set_can_shrink(true);
        picture.set_hexpand(true);
        picture.set_vexpand(true);
        picture.add_css_class("hero-art");
        overlay.set_child(Some(&picture));
        image_loader::load_image_async(
            &picture,
            meta.background.as_deref().or(meta.poster.as_deref()),
        );

        // The web `details-backdrop` (70vh) fades into the page.
        let shade = GtkBox::new(Orientation::Vertical, 0);
        shade.add_css_class("details-hero-shade");
        shade.set_halign(Align::Fill);
        shade.set_valign(Align::Fill);
        shade.set_vexpand(true);
        overlay.add_overlay(&shade);

        let head = GtkBox::new(Orientation::Horizontal, 28);
        head.set_direction(crate::gtk_ui::i18n::text_direction());
        head.set_valign(Align::End);
        head.set_halign(Align::Fill);
        head.set_margin_start(40);
        head.set_margin_end(40);
        head.set_margin_bottom(24);

        let poster = crate::gtk_ui::artwork::ArtworkWidget::new(
            crate::gtk_ui::px(210),
            crate::gtk_ui::px(315),
            12.0,
        );
        poster.add_css_class("details-poster");
        if let Some(url) = meta.poster.as_deref().filter(|url| !url.trim().is_empty()) {
            let target = poster.clone();
            image_loader::load_texture_async(url, move |texture| target.set_texture(texture));
        }
        head.append(&poster);

        let info = GtkBox::new(Orientation::Vertical, 10);
        info.set_direction(crate::gtk_ui::i18n::text_direction());
        info.set_hexpand(true);
        info.set_valign(Align::End);

        let title = Label::new(Some(&meta.name));
        title.add_css_class("details-title");
        title.set_xalign(crate::gtk_ui::i18n::start_align());
        title.set_halign(Align::Fill);
        title.set_wrap(true);
        title.set_max_width_chars(40);
        info.append(&title);

        let watched = self.is_watched(meta, None, None);
        if watched {
            let badge = Label::new(Some(&t("✓ تمت المشاهدة")));
            badge.add_css_class("watched-badge");
            badge.set_xalign(crate::gtk_ui::i18n::start_align());
            badge.set_halign(Align::Fill);
            info.append(&badge);
        }

        let mut pieces: Vec<String> = Vec::new();
        if let Some(value) = meta.release_info.clone() {
            pieces.push(value);
        }
        if let Some(runtime) = meta.runtime.clone() {
            pieces.push(runtime);
        }
        if let Some(rating) = meta.imdb_rating.clone() {
            pieces.push(format!("IMDb {rating}"));
        }
        if !pieces.is_empty() {
            let line = Label::new(Some(&pieces.join("  ·  ")));
            line.add_css_class("hero-meta");
            line.set_xalign(crate::gtk_ui::i18n::start_align());
            line.set_halign(Align::Fill);
            line.set_wrap(true);
            info.append(&line);
        }
        if settings.meta_screen.show_overall_ratings && !ratings.is_empty() {
            let chips = GtkBox::new(Orientation::Horizontal, 6);
            chips.set_direction(crate::gtk_ui::i18n::text_direction());
            chips.set_halign(Align::Start);
            chips.set_margin_top(4);
            for rating in ratings {
                chips.append(&rating_chip(rating));
            }
            info.append(&chips);
        }

        if let Some(description) = meta.description.as_deref().filter(|text| !text.is_empty()) {
            let text = Label::new(Some(description));
            text.add_css_class("details-description");
            text.set_xalign(crate::gtk_ui::i18n::start_align());
            text.set_halign(Align::Fill);
            text.set_wrap(true);
            text.set_lines(3);
            text.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            text.set_max_width_chars(80);
            info.append(&text);
        }

        let actions = GtkBox::new(Orientation::Horizontal, 10);
        actions.set_halign(Align::Start);
        actions.set_direction(crate::gtk_ui::i18n::text_direction());
        if settings.meta_screen.section_enabled("actions") {
            let play = Button::with_label(&t("▶  تشغيل"));
            play.add_css_class("primary");
            {
                let screen = self.clone();
                let meta = meta.clone();
                // Content warnings are never shown: playback starts straight away.
                play.connect_clicked(move |_| {
                    (screen.on_play)(movie_item(&meta));
                });
            }
            actions.append(&play);

            let favorite = Button::with_label(
                &(if self.is_favorite(meta) {
                    t("★ في المفضلة")
                } else {
                    t("☆ المفضلة")
                }),
            );
            favorite.add_css_class("secondary");
            {
                let screen = self.clone();
                let meta = meta.clone();
                let button = favorite.clone();
                favorite.connect_clicked(move |_| {
                    let saved = screen.toggle_favorite(&meta);
                    button.set_label(
                        &(if saved {
                            t("★ في المفضلة")
                        } else {
                            t("☆ المفضلة")
                        }),
                    );
                });
            }
            actions.append(&favorite);

            if let Some(trailer) = trailer {
                let watch = Button::with_label(&t("▶ تريلر"));
                watch.add_css_class("secondary");
                let on_trailer = self.on_trailer.clone();
                let key = trailer.key.clone();
                watch.connect_clicked(move |_| on_trailer(key.clone()));
                actions.append(&watch);
            }

            let watched_button = Button::with_label(
                &(if watched {
                    t("✓ تمت المشاهدة")
                } else {
                    t("○ علامة مشاهدة")
                }),
            );
            watched_button.add_css_class("secondary");
            {
                let screen = self.clone();
                let meta = meta.clone();
                let button = watched_button.clone();
                watched_button.connect_clicked(move |_| {
                    let saved = screen.toggle_watched(&meta, None, None);
                    button.set_label(
                        &(if saved {
                            t("✓ تمت المشاهدة")
                        } else {
                            t("○ علامة مشاهدة")
                        }),
                    );
                });
            }
            actions.append(&watched_button);
        }
        info.append(&actions);
        head.append(&info);
        overlay.add_overlay(&head);
        // Floating round back button on the hero's top corner, as the original desktop layout
        // (`NuvioBackButton` over the backdrop), not inside the actions row.
        let back = components::back_button({
            let on_back = self.on_back.clone();
            move || on_back()
        });
        back.set_valign(Align::Start);
        back.set_margin_top(18);
        back.set_margin_start(24);
        back.set_margin_end(24);
        overlay.add_overlay(&back);
        overlay
    }

    fn seasons(self: &Rc<Self>, meta: &MetaDetails, seasons: &[i64]) -> GtkBox {
        let block = GtkBox::new(Orientation::Vertical, 10);
        block.set_direction(crate::gtk_ui::i18n::text_direction());
        block.set_margin_start(32);
        block.set_margin_end(32);
        block.set_margin_bottom(30);

        let header = GtkBox::new(Orientation::Horizontal, 10);
        header.set_direction(crate::gtk_ui::i18n::text_direction());
        let label = Label::new(Some(&t("الحلقات")));
        label.add_css_class("row-title");
        let names: Vec<String> = seasons
            .iter()
            .map(|season| {
                if *season == 0 {
                    t("حلقات خاصة")
                } else {
                    crate::gtk_ui::i18n::t_fmt("الموسم {}", &[format!("{}", season)])
                }
            })
            .collect();
        let names_ref: Vec<&str> = names.iter().map(String::as_str).collect();
        let dropdown = DropDown::from_strings(&names_ref);
        let episodes = GtkBox::new(Orientation::Vertical, 6);
        episodes.set_direction(crate::gtk_ui::i18n::text_direction());
        *self.episodes.borrow_mut() = Some(episodes.clone());
        {
            let screen = self.clone();
            let meta = meta.clone();
            let seasons = seasons.to_vec();
            dropdown.connect_selected_notify(move |dropdown| {
                let index = dropdown.selected() as usize;
                if let Some(season) = seasons.get(index) {
                    screen.render_episodes(&meta, *season);
                }
            });
        }
        header.append(&label);
        header.append(&dropdown);
        block.append(&header);
        block.append(&episodes);
        if let Some(first) = seasons.first() {
            self.render_episodes(meta, *first);
        }
        block
    }

    fn render_episodes(self: &Rc<Self>, meta: &MetaDetails, season: i64) {
        let Some(container) = self.episodes.borrow().clone() else {
            return;
        };
        clear(&container);
        let mut episodes: Vec<&MetaVideo> = meta
            .videos
            .iter()
            .filter(|video| video.season == Some(season))
            .collect();
        episodes.sort_by_key(|video| video.episode.unwrap_or(0));
        if episodes.is_empty() {
            let empty = Label::new(Some(&t("لا توجد حلقات لهذا الموسم.")));
            empty.add_css_class("muted");
            empty.set_xalign(crate::gtk_ui::i18n::start_align());
            empty.set_halign(Align::Fill);
            container.append(&empty);
            return;
        }
        for video in episodes {
            let row = GtkBox::new(Orientation::Horizontal, 8);
            row.set_direction(crate::gtk_ui::i18n::text_direction());
            row.add_css_class("episode-row");
            let play = Button::new();
            play.add_css_class("episode-play");
            play.set_hexpand(true);
            let line = GtkBox::new(Orientation::Horizontal, 12);
            line.set_direction(crate::gtk_ui::i18n::text_direction());
            if let Some(thumbnail) = video.thumbnail.as_deref() {
                let picture = crate::gtk_ui::artwork::ArtworkWidget::new(
                    crate::gtk_ui::px(120),
                    crate::gtk_ui::px(68),
                    8.0,
                );
                let target = picture.clone();
                image_loader::load_texture_async(thumbnail, move |texture| {
                    target.set_texture(texture)
                });
                picture.add_css_class("episode-thumb");
                line.append(&picture);
            }
            let text = GtkBox::new(Orientation::Vertical, 2);
            text.set_hexpand(true);
            text.set_direction(crate::gtk_ui::i18n::text_direction());
            let heading = match (video.season, video.episode) {
                (Some(_), Some(episode)) => crate::gtk_ui::i18n::t_fmt(
                    "الحلقة {} · {}",
                    &[format!("{}", episode), format!("{}", video.title)],
                ),
                _ => video.title.clone(),
            };
            let title = Label::new(Some(&heading));
            title.add_css_class("episode-title");
            title.set_xalign(crate::gtk_ui::i18n::start_align());
            title.set_halign(Align::Fill);
            title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            text.append(&title);
            if let Some(overview) = video.overview.as_deref().filter(|text| !text.is_empty()) {
                let overview = Label::new(Some(overview));
                overview.add_css_class("muted");
                overview.set_xalign(crate::gtk_ui::i18n::start_align());
                overview.set_halign(Align::Fill);
                overview.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                overview.set_max_width_chars(90);
                text.append(&overview);
            }
            line.append(&text);
            play.set_child(Some(&line));

            let season_number = video.season.map(|value| value as i32);
            let episode_number = video.episode.map(|value| value as i32);
            let seen = self.is_watched(meta, season_number, episode_number);
            if seen {
                play.add_css_class("watched");
            }
            let watched_button = Button::with_label(if seen { "✓" } else { "○" });
            watched_button.add_css_class("chip");
            watched_button.set_tooltip_text(Some(&t("علامة مشاهدة")));
            {
                let screen = self.clone();
                let meta = meta.clone();
                let play_row = play.clone();
                let button = watched_button.clone();
                watched_button.connect_clicked(move |_| {
                    let saved = screen.toggle_watched(&meta, season_number, episode_number);
                    button.set_label(if saved { "✓" } else { "○" });
                    if saved {
                        play_row.add_css_class("watched");
                    } else {
                        play_row.remove_css_class("watched");
                    }
                });
            }
            {
                let meta = meta.clone();
                let video = video.clone();
                let on_play = self.on_play.clone();
                play.connect_clicked(move |_| on_play(episode_item(&meta, &video)));
            }
            row.append(&watched_button);
            row.append(&play);
            container.append(&row);
        }
    }

    fn is_favorite(&self, meta: &MetaDetails) -> bool {
        let profile = self.core.active_profile();
        self.core
            .app_store
            .favorites(profile)
            .map(|items| {
                items
                    .iter()
                    .any(|item| item.id == meta.id && item.content_type == meta.content_type)
            })
            .unwrap_or(false)
    }

    fn toggle_favorite(&self, meta: &MetaDetails) -> bool {
        let profile = self.core.active_profile();
        let item = LibraryItem {
            id: meta.id.clone(),
            content_type: meta.content_type.clone(),
            name: meta.name.clone(),
            poster: meta.poster.clone(),
            banner: meta.background.clone(),
            logo: meta.logo.clone(),
            description: meta.description.clone(),
            release_info: meta.release_info.clone(),
            imdb_rating: meta.imdb_rating.clone(),
            genres: meta.genres.clone(),
            poster_shape: "poster".into(),
            saved_at_epoch_ms: 0,
            addon_base_url: None,
        };
        self.core
            .app_store
            .toggle_favorite(profile, item)
            .unwrap_or(false)
    }
}

pub fn movie_item(meta: &MetaDetails) -> PlaybackItem {
    PlaybackItem {
        content_type: meta.content_type.clone(),
        parent_meta_id: meta.id.clone(),
        parent_meta_type: meta.content_type.clone(),
        video_id: meta
            .default_video_id
            .clone()
            .unwrap_or_else(|| meta.id.clone()),
        title: meta.name.clone(),
        logo: meta.logo.clone(),
        poster: meta.poster.clone(),
        background: meta.background.clone(),
        season_number: None,
        episode_number: None,
        episode_title: None,
        episode_thumbnail: None,
        release_info: meta.release_info.clone(),
        provider_name: None,
        last_stream_title: None,
        original_title: meta.original_name.clone(),
    }
}

pub fn episode_item(meta: &MetaDetails, video: &MetaVideo) -> PlaybackItem {
    PlaybackItem {
        content_type: meta.content_type.clone(),
        parent_meta_id: meta.id.clone(),
        parent_meta_type: meta.content_type.clone(),
        video_id: video.id.clone(),
        title: meta.name.clone(),
        logo: meta.logo.clone(),
        poster: meta.poster.clone(),
        background: meta.background.clone(),
        season_number: video.season.map(|season| season as i32),
        episode_number: video.episode.map(|episode| episode as i32),
        episode_title: Some(video.title.clone()),
        episode_thumbnail: video.thumbnail.clone(),
        release_info: meta.release_info.clone(),
        provider_name: None,
        last_stream_title: None,
        original_title: meta.original_name.clone(),
    }
}

/// One studio/network pill (the web `.company-logo`): the logo on a white plate, or the name.
fn company_logo(
    screen: &DetailsScreen,
    company: &nuvio_core::meta::MetaCompany,
    kind: &str,
) -> gtk4::Widget {
    let content = GtkBox::new(Orientation::Horizontal, 0);
    content.set_halign(Align::Center);
    content.set_valign(Align::Center);
    if let Some(url) = company.logo.as_deref().filter(|url| !url.trim().is_empty()) {
        let picture = Picture::new();
        picture.set_content_fit(ContentFit::Contain);
        picture.set_size_request(crate::gtk_ui::px(90), crate::gtk_ui::px(18));
        picture.set_can_shrink(true);
        image_loader::load_image_async(&picture, Some(url));
        content.append(&picture);
    } else {
        let label = Label::new(Some(&company.name));
        label.add_css_class("company-logo-name");
        content.append(&label);
    }
    if let Some(id) = company.id {
        let button = Button::new();
        button.add_css_class("company-logo");
        button.set_tooltip_text(Some(&company.name));
        button.set_child(Some(&content));
        let on_entity = screen.on_entity.clone();
        let name = company.name.clone();
        let kind = kind.to_string();
        button.connect_clicked(move |_| on_entity(&kind, id, &name));
        button.upcast()
    } else {
        content.add_css_class("company-logo");
        content.set_tooltip_text(Some(&company.name));
        content.upcast()
    }
}

/// Short label of an MDBList source and its value, exactly as the web details header (`ratingSource`
/// / `ratingValue`): `84% Audience`, `2.7/5 LB`, `6.4 IMDb`.
fn rating_chip(rating: &nuvio_app::services::mdblist::Rating) -> GtkBox {
    let source = match rating.source.as_str() {
        "imdb" => "IMDb".to_string(),
        "tmdb" => "TMDB".to_string(),
        "tomatoes" => "RT".to_string(),
        "metacritic" => "MC".to_string(),
        "trakt" => "Trakt".to_string(),
        "letterboxd" => "LB".to_string(),
        "audience" => "Audience".to_string(),
        "mal" => "MAL".to_string(),
        other => other.to_string(),
    };
    let value = match rating.source.as_str() {
        "imdb" | "mal" => format!("{:.1}", rating.value),
        "letterboxd" => format!("{:.1}/5", rating.value),
        _ => format!("{}%", rating.value.round() as i64),
    };
    let chip = GtkBox::new(Orientation::Horizontal, 4);
    chip.add_css_class("rating-chip");
    chip.set_valign(Align::Center);
    if rating.certified {
        chip.add_css_class("certified");
    }
    let source = Label::new(Some(&source));
    source.add_css_class("rating-source");
    let value = Label::new(Some(&value));
    value.add_css_class("rating-value");
    // The web renders `84% Audience` (value, then the bold source) in the RTL header.
    chip.append(&value);
    chip.append(&source);
    chip
}

fn clear(container: &GtkBox) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}
