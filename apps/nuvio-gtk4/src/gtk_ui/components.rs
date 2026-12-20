//! Poster cards, horizontal catalog rows and the home hero banner.

use crate::gtk_ui::artwork::ArtworkWidget;
use crate::gtk_ui::i18n::t;
use crate::gtk_ui::image_loader;
use crate::gtk_ui::px;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, ContentFit, Label, Orientation, Overlay, Picture, PolicyType,
    ScrolledWindow,
};
use nuvio_core::catalog::MetaPreview;
use nuvio_store::library::{HistoryEntry, ProgressEntry};

pub const POSTER_WIDTH: i32 = 150;
pub const POSTER_HEIGHT: i32 = 225;
pub const META_LANDSCAPE_WIDTH: i32 = 270;
pub const META_LANDSCAPE_HEIGHT: i32 = 152;
pub const CONTINUE_WIDTH: i32 = 380;
pub const CONTINUE_HEIGHT: i32 = 169;

/// Poster size after applying the platform UI scale.
pub fn poster_width() -> i32 {
    px(POSTER_WIDTH)
}

pub fn poster_height() -> i32 {
    px(POSTER_HEIGHT)
}

/// One card: artwork, optional badge (rating), title, subtitle and resume progress.
pub struct CardSpec<'a> {
    pub title: &'a str,
    pub subtitle: Option<&'a str>,
    pub image: Option<&'a str>,
    pub width: i32,
    pub height: i32,
    pub badge: Option<&'a str>,
    pub progress: Option<f64>,
    /// Animated cover played only while the pointer is over the card (the original's hover GIF).
    pub animation: Option<&'a str>,
    /// Fit inside the tile (brand logos) instead of cover-cropping.
    pub contain: bool,
}

/// The round back button every screen uses, as the original's icon button: an arrow that
/// follows the reading direction and the translated "Back" as its accessible name and tooltip.
///
/// The shell is Arabic-first and sets the whole interface to RTL, so the button belongs on the
/// absolute right and the arrow points back towards the start (right). Do not infer this from the
/// translated label: in English ("Back") that would move the button to the left of the RTL layout.
pub fn back_button(on_back: impl Fn() + 'static) -> Button {
    let button = Button::new();
    button.add_css_class("secondary");
    button.add_css_class("back-button");
    button.set_valign(Align::Center);
    let arrow = Label::new(None);
    arrow.add_css_class("back-arrow");
    button.set_child(Some(&arrow));
    let label = t("رجوع");
    // The arrow follows the reading direction: back points towards the start side
    // (right in Arabic, left in every LTR language), and so does the button's place.
    let rtl = crate::gtk_ui::i18n::is_rtl(crate::gtk_ui::i18n::current_code());
    arrow.set_text(if rtl { "→" } else { "←" });
    button.set_halign(Align::Start);
    button.set_tooltip_text(Some(&label));
    button.update_property(&[gtk4::accessible::Property::Label(&label)]);
    button.connect_clicked(move |_| on_back());
    button
}

pub fn card(spec: CardSpec<'_>, expand: bool, on_click: impl Fn() + 'static) -> Button {
    let button = Button::new();
    button.add_css_class("poster-card-btn");
    button.set_valign(Align::Start);
    // Grid cards fill their column (the web's `1fr`): posters stay next to each other instead of
    // floating inside a wide column with a gap. Row cards keep their fixed width.
    button.set_halign(if expand { Align::Fill } else { Align::Start });
    button.set_hexpand(expand);

    let column = GtkBox::new(Orientation::Vertical, 0);
    column.set_direction(crate::gtk_ui::i18n::text_direction());
    column.set_halign(if expand { Align::Fill } else { Align::Start });
    column.set_hexpand(expand);
    column.set_size_request(spec.width, -1);
    column.add_css_class("poster-card");

    let drawing = ArtworkWidget::new(spec.width, spec.height, 12.0);
    drawing.set_contain(spec.contain);
    if let Some(fraction) = spec.progress.filter(|value| *value > 0.0) {
        drawing.set_progress(Some(fraction));
    }
    let fallback = Label::new(Some(
        &spec
            .title
            .chars()
            .next()
            .unwrap_or('?')
            .to_uppercase()
            .to_string(),
    ));
    fallback.add_css_class("card-fallback");
    fallback.set_halign(Align::Center);
    fallback.set_valign(Align::Center);
    fallback.set_hexpand(true);
    fallback.set_vexpand(true);
    if let Some(url) = spec.image.filter(|value| !value.trim().is_empty()) {
        let url = url.to_string();
        // Weak: the pending closure is stored inside the widget, so a strong clone would keep
        // every off-screen card alive after Home reloads.
        let target = drawing.downgrade();
        let fallback = fallback.clone();
        // Load on first draw, not while building the row: Home creates hundreds of cards and
        // fetching every cover up-front was the main reason the first paint crawled.
        drawing.defer_load(move || {
            let Some(target) = target.upgrade() else {
                return;
            };
            image_loader::load_texture_async(&url, move |texture| {
                target.set_texture(texture);
                fallback.set_visible(false);
            });
        });
    }
    if let Some(animation) = spec.animation.filter(|value| !value.trim().is_empty()) {
        let drawing = drawing.clone();
        let still = spec.image.map(str::to_string);
        let motion = gtk4::EventControllerMotion::new();
        {
            let drawing = drawing.clone();
            let animation = animation.to_string();
            motion.connect_enter(move |_, _, _| {
                image_loader::load_artwork_async(&animation, drawing.clone(), || {});
            });
        }
        {
            let drawing = drawing.clone();
            motion.connect_leave(move |_| {
                drawing.bump_animation_token();
                if let Some(still) = still.as_deref() {
                    let drawing = drawing.clone();
                    image_loader::load_texture_async(still, move |texture| {
                        drawing.set_texture(texture);
                    });
                }
            });
        }
        button.add_controller(motion);
    }
    let art = Overlay::new();
    art.add_css_class("card-art");
    art.set_halign(if expand { Align::Fill } else { Align::Start });
    art.set_valign(Align::Start);
    art.set_hexpand(expand);
    art.set_size_request(spec.width, spec.height);
    if expand {
        drawing.set_hexpand(true);
        drawing.set_halign(Align::Fill);
        drawing.set_valign(Align::Fill);
    }
    art.set_child(Some(&drawing));
    art.add_overlay(&fallback);

    if let Some(badge) = spec.badge.filter(|value| !value.trim().is_empty()) {
        let label = Label::new(Some(badge));
        label.add_css_class("card-badge");
        label.set_halign(Align::End);
        label.set_valign(Align::Start);
        label.set_margin_top(6);
        label.set_margin_end(6);
        art.add_overlay(&label);
    }

    let title = Label::new(Some(spec.title));
    title.add_css_class("card-title");
    title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    // The text must never widen the card past its poster: the grid packs cards at their
    // natural width, so a long title would otherwise stretch the whole column.
    title.set_max_width_chars(15);
    title.set_xalign(crate::gtk_ui::i18n::start_align());
    title.set_halign(Align::Fill);
    column.append(&art);
    column.append(&title);
    if let Some(subtitle) = spec.subtitle.filter(|value| !value.trim().is_empty()) {
        let subtitle = Label::new(Some(subtitle));
        subtitle.add_css_class("card-subtitle");
        subtitle.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        subtitle.set_max_width_chars(17);
        subtitle.set_xalign(crate::gtk_ui::i18n::start_align());
        subtitle.set_halign(Align::Fill);
        column.append(&subtitle);
    }
    button.set_child(Some(&column));
    button.connect_clicked(move |_| on_click());
    button
}

pub fn meta_card(item: &MetaPreview, on_open: &std::rc::Rc<dyn Fn(MetaPreview)>) -> Button {
    let landscape = matches!(
        item.poster_shape,
        nuvio_core::catalog::PosterShape::Landscape
    ) || item.poster.is_none();
    let (width, height) = if landscape {
        (px(META_LANDSCAPE_WIDTH), px(META_LANDSCAPE_HEIGHT))
    } else {
        (px(POSTER_WIDTH), px(POSTER_HEIGHT))
    };
    let image = if landscape {
        item.landscape_poster
            .as_deref()
            .or(item.banner.as_deref())
            .or(item.poster.as_deref())
    } else {
        item.poster.as_deref()
    };
    let subtitle = item.release_info.clone();
    let spec = CardSpec {
        title: &item.name,
        subtitle: subtitle.as_deref(),
        image,
        width,
        height,
        badge: item.imdb_rating.as_deref(),
        progress: None,
        animation: None,
        contain: false,
    };
    let button = card(spec, false, {
        let item = item.clone();
        let on_open = on_open.clone();
        move || on_open(item.clone())
    });
    attach_hover_preview(&button, item);
    button
}

/// The same card, sized for a grid: a 2:3 poster that fills its column (see `card`).
pub fn meta_grid_card(item: &MetaPreview, on_open: &std::rc::Rc<dyn Fn(MetaPreview)>) -> Button {
    let image = item
        .poster
        .as_deref()
        .or(item.landscape_poster.as_deref())
        .or(item.banner.as_deref());
    let subtitle = item.release_info.clone();
    let spec = CardSpec {
        title: &item.name,
        subtitle: subtitle.as_deref(),
        image,
        width: px(POSTER_WIDTH),
        height: px(POSTER_HEIGHT),
        badge: item.imdb_rating.as_deref(),
        progress: None,
        animation: None,
        contain: false,
    };
    let button = card(spec, true, {
        let item = item.clone();
        let on_open = on_open.clone();
        move || on_open(item.clone())
    });
    attach_hover_preview(&button, item);
    button
}

/// Desktop hover preview of a poster card (web `HoverPreview`): artwork, title, metadata and the
/// first lines of the description. GTK has no CSS `transform`, so the popup is the preview.
fn attach_hover_preview(button: &Button, item: &MetaPreview) {
    let popover: std::rc::Rc<std::cell::RefCell<Option<gtk4::Popover>>> =
        std::rc::Rc::new(std::cell::RefCell::new(None));
    let timer: std::rc::Rc<std::cell::RefCell<Option<gtk4::glib::SourceId>>> =
        std::rc::Rc::new(std::cell::RefCell::new(None));
    let item = item.clone();
    let motion = gtk4::EventControllerMotion::new();
    {
        let button = button.clone();
        let popover = popover.clone();
        let timer = timer.clone();
        motion.connect_enter(move |_, _, _| {
            if timer.borrow().is_some() {
                return;
            }
            if let Some(id) = timer.borrow_mut().take() {
                id.remove();
            }
            // Create the popup lazily: hundreds of cards must not build one each at start-up.
            if popover.borrow().is_none() {
                *popover.borrow_mut() = Some(build_hover_preview(&button, &item));
            }
            let popover_for_timer = popover.clone();
            let timer_for_timer = timer.clone();
            let id =
                gtk4::glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
                    *timer_for_timer.borrow_mut() = None;
                    if let Some(popup) = popover_for_timer.borrow().as_ref() {
                        popup.popup();
                    }
                    gtk4::glib::ControlFlow::Break
                });
            *timer.borrow_mut() = Some(id);
        });
    }
    {
        let popover = popover.clone();
        let timer = timer.clone();
        motion.connect_leave(move |_| {
            if let Some(id) = timer.borrow_mut().take() {
                id.remove();
            }
            if let Some(popup) = popover.borrow().as_ref() {
                popup.popdown();
            }
        });
    }
    button.add_controller(motion);
}

fn build_hover_preview(button: &Button, item: &MetaPreview) -> gtk4::Popover {
    let popover = gtk4::Popover::new();
    popover.set_parent(button);
    popover.set_autohide(false);
    popover.set_has_arrow(false);
    popover.set_position(gtk4::PositionType::Top);
    popover.set_can_focus(false);
    popover.add_css_class("hover-preview");

    let content = GtkBox::new(Orientation::Vertical, 0);
    content.set_size_request(px(420), -1);
    content.set_direction(crate::gtk_ui::i18n::text_direction());
    let art = ArtworkWidget::new(px(420), px(236), 14.0);
    if let Some(url) = item
        .banner
        .as_deref()
        .or(item.landscape_poster.as_deref())
        .or(item.poster.as_deref())
    {
        let target = art.clone();
        image_loader::load_texture_async(url, move |texture| target.set_texture(texture));
    }
    content.append(&art);

    let body = GtkBox::new(Orientation::Vertical, 4);
    body.set_direction(crate::gtk_ui::i18n::text_direction());
    body.set_margin_top(12);
    body.set_margin_bottom(14);
    body.set_margin_start(14);
    body.set_margin_end(14);
    let title = Label::new(Some(&item.name));
    title.add_css_class("hover-preview-title");
    title.set_xalign(crate::gtk_ui::i18n::start_align());
    title.set_halign(Align::Fill);
    title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    body.append(&title);

    let mut meta: Vec<String> = Vec::new();
    meta.push(if item.content_type == "series" {
        t("مسلسل")
    } else {
        t("فيلم")
    });
    if let Some(info) = item.release_info.clone() {
        meta.push(info);
    }
    if let Some(rating) = item.imdb_rating.clone() {
        meta.push(format!("IMDb {rating}"));
    }
    let meta = Label::new(Some(&meta.join(" · ")));
    meta.add_css_class("hover-preview-meta");
    meta.set_xalign(crate::gtk_ui::i18n::start_align());
    meta.set_halign(Align::Fill);
    meta.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    body.append(&meta);

    if let Some(description) = item.description.as_deref().filter(|text| !text.is_empty()) {
        let text = Label::new(Some(description));
        text.add_css_class("hover-preview-desc");
        text.set_xalign(crate::gtk_ui::i18n::start_align());
        text.set_halign(Align::Fill);
        text.set_wrap(true);
        text.set_lines(3);
        text.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        body.append(&text);
    }
    content.append(&body);
    popover.set_child(Some(&content));
    popover
}

pub fn continue_card(
    entry: &ProgressEntry,
    on_open: &std::rc::Rc<dyn Fn(ProgressEntry)>,
) -> Button {
    let fraction = if entry.duration_ms > 0 {
        entry.last_position_ms as f64 / entry.duration_ms as f64
    } else {
        0.0
    };
    let episode = match (entry.season_number, entry.episode_number) {
        (Some(season), Some(episode)) => Some(format!("S{season:02}E{episode:02}")),
        _ => None,
    };
    let image = entry
        .episode_thumbnail
        .as_deref()
        .or(entry.background.as_deref())
        .or(entry.poster.as_deref());
    let spec = CardSpec {
        title: &entry.title,
        subtitle: episode.as_deref(),
        image,
        width: px(CONTINUE_WIDTH),
        height: px(CONTINUE_HEIGHT),
        badge: None,
        progress: Some(fraction),
        animation: None,
        contain: false,
    };
    let entry = entry.clone();
    let on_open = on_open.clone();
    card(spec, false, move || on_open(entry.clone()))
}

/// A next-episode card: the episode after a finished one, resumed through the same
/// continue path (its own progress key is computed, never the `next:` merge key).
pub fn next_up_card(entry: &HistoryEntry, on_open: &std::rc::Rc<dyn Fn(ProgressEntry)>) -> Button {
    let progress = ProgressEntry {
        content_type: entry.meta_type.clone(),
        parent_meta_id: entry.meta_id.clone(),
        parent_meta_type: entry.meta_type.clone(),
        video_id: entry
            .video_id
            .clone()
            .unwrap_or_else(|| entry.meta_id.clone()),
        title: entry.title.clone(),
        logo: None,
        poster: entry.poster.clone(),
        background: entry.background.clone(),
        season_number: entry.season,
        episode_number: entry.episode,
        episode_title: entry.episode_title.clone(),
        episode_thumbnail: None,
        last_position_ms: entry.position_ms,
        duration_ms: entry.duration_ms,
        last_updated_epoch_ms: entry.last_watched_epoch_ms,
        provider_name: None,
        last_stream_title: None,
        is_completed: false,
        progress_percent: None,
        progress_key: None,
        watched_percent: 90,
    };
    continue_card(&progress, on_open)
}

/// A titled horizontal strip of cards inside its own scroller.
pub fn section(title: &str, cards: Vec<Button>) -> GtkBox {
    section_with_action(title, cards, None)
}

/// One Home catalog row, as the web `CatalogRow`: title, addon name, scroll arrows and a final
/// "+" card that opens the whole catalog ("Ver todos").
pub fn catalog_row(
    title: &str,
    addon: &str,
    cards: Vec<Button>,
    on_see_all: Option<std::rc::Rc<dyn Fn()>>,
) -> GtkBox {
    let block = GtkBox::new(Orientation::Vertical, px(10));
    block.add_css_class("home-row");
    block.set_direction(crate::gtk_ui::i18n::text_direction());

    let header = GtkBox::new(Orientation::Horizontal, px(10));
    header.set_direction(crate::gtk_ui::i18n::text_direction());
    header.set_margin_start(px(32));
    header.set_margin_end(px(32));
    let heading = Label::new(Some(title));
    heading.add_css_class("row-title");
    heading.set_xalign(crate::gtk_ui::i18n::start_align());
    heading.set_halign(Align::Fill);
    heading.set_hexpand(true);
    header.append(&heading);
    if !addon.trim().is_empty() {
        let addon_label = Label::new(Some(addon));
        addon_label.add_css_class("row-addon");
        header.append(&addon_label);
    }

    let strip = GtkBox::new(Orientation::Horizontal, px(14));
    strip.set_direction(crate::gtk_ui::i18n::text_direction());
    strip.set_margin_start(px(22));
    strip.set_margin_end(px(32));
    for card in cards {
        strip.append(&card);
    }
    if let Some(on_see_all) = on_see_all {
        strip.append(&see_all_card(on_see_all));
    }
    // The web hides every scrollbar (`* { scrollbar-width: none }`): rows move with the arrows,
    // the mouse wheel, a drag or the keyboard, never with a bar under the posters. `External`
    // keeps the row scrollable *and* shrinkable (a `Never` policy would force the window to the
    // width of every card in the row).
    let scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::External)
        .vscrollbar_policy(PolicyType::Never)
        .propagate_natural_height(true)
        .propagate_natural_width(false)
        .child(&strip)
        .build();
    scroll.add_css_class("row-scroll");
    drag_to_scroll(&scroll, &strip);
    snap_to_start(&scroll);
    {
        let (previous, next) = row_arrows(&scroll);
        header.append(&previous);
        header.append(&next);
    }
    block.append(&header);
    block.append(&scroll);
    block
}

fn see_all_card(on_click: std::rc::Rc<dyn Fn()>) -> Button {
    let button = Button::new();
    button.add_css_class("poster-card-btn");
    button.set_valign(Align::Start);
    let column = GtkBox::new(Orientation::Vertical, 0);
    column.set_direction(crate::gtk_ui::i18n::text_direction());
    let art = GtkBox::new(Orientation::Vertical, 0);
    art.add_css_class("card-art");
    art.add_css_class("see-all-card");
    art.set_size_request(px(POSTER_WIDTH), px(POSTER_HEIGHT));
    art.set_halign(Align::Center);
    art.set_valign(Align::Center);
    let plus = Label::new(Some("+"));
    plus.add_css_class("see-all-plus");
    plus.set_halign(Align::Center);
    plus.set_valign(Align::Center);
    plus.set_vexpand(true);
    art.append(&plus);
    let title = Label::new(Some(&t("عرض الكل")));
    title.add_css_class("card-title");
    title.set_xalign(crate::gtk_ui::i18n::start_align());
    title.set_halign(Align::Fill);
    column.append(&art);
    column.append(&title);
    button.set_child(Some(&column));
    button.connect_clicked(move |_| on_click());
    button
}

pub fn section_with_action(title: &str, cards: Vec<Button>, action: Option<Button>) -> GtkBox {
    let block = GtkBox::new(Orientation::Vertical, px(10));
    block.add_css_class("home-row");
    block.set_direction(crate::gtk_ui::i18n::text_direction());
    let header = GtkBox::new(Orientation::Horizontal, px(10));
    header.set_direction(crate::gtk_ui::i18n::text_direction());
    header.set_margin_start(px(32));
    header.set_margin_end(px(32));
    let heading = Label::new(Some(title));
    heading.add_css_class("row-title");
    heading.set_xalign(crate::gtk_ui::i18n::start_align());
    heading.set_halign(Align::Fill);
    heading.set_hexpand(true);
    header.append(&heading);
    if let Some(button) = action {
        header.append(&button);
    }
    let strip = GtkBox::new(Orientation::Horizontal, px(14));
    strip.set_direction(crate::gtk_ui::i18n::text_direction());
    strip.set_margin_start(px(22));
    strip.set_margin_end(px(32));
    for card in cards {
        strip.append(&card);
    }
    // No bar under the posters here either; `External` keeps the row scrollable and narrow.
    let scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::External)
        .vscrollbar_policy(PolicyType::Never)
        .propagate_natural_height(true)
        .propagate_natural_width(false)
        .child(&strip)
        .build();
    scroll.add_css_class("row-scroll");
    drag_to_scroll(&scroll, &strip);
    snap_to_start(&scroll);
    {
        let (previous, next) = row_arrows(&scroll);
        header.append(&previous);
        header.append(&next);
    }
    block.append(&header);
    block.append(&scroll);
    block
}

/// The previous/next pair above a row: one page (85%) at a time, like the web `CatalogRow`.
/// Glyphs and step signs follow the reading direction: in LTR previous is `‹` towards the
/// start (lower adjustment), in RTL it is `›` towards the start (higher adjustment, where
/// an RTL scroller's start edge sits).
fn row_arrows(scroll: &ScrolledWindow) -> (Button, Button) {
    let rtl = crate::gtk_ui::i18n::text_direction() == gtk4::TextDirection::Rtl;
    let previous = Button::with_label(if rtl { "›" } else { "‹" });
    previous.add_css_class("round-icon");
    let next = Button::with_label(if rtl { "‹" } else { "›" });
    next.add_css_class("round-icon");
    // Mouse-only affordance: the keyboard moves between the cards, never between the arrows.
    previous.set_can_focus(false);
    previous.set_focusable(false);
    previous.add_css_class("nav-skip");
    next.set_can_focus(false);
    next.set_focusable(false);
    next.add_css_class("nav-skip");
    let adjustment = scroll.hadjustment();
    let step = |adjustment: &gtk4::Adjustment, direction: f64| {
        let page = adjustment.page_size();
        let value = adjustment.value() + direction * page * 0.85;
        adjustment.set_value(value.clamp(
            adjustment.lower(),
            (adjustment.upper() - page).max(adjustment.lower()),
        ));
    };
    let previous_sign = if rtl { 1.0 } else { -1.0 };
    {
        let adjustment = adjustment.clone();
        previous.connect_clicked(move |_| step(&adjustment, previous_sign));
    }
    {
        let adjustment = adjustment.clone();
        next.connect_clicked(move |_| step(&adjustment, -previous_sign));
    }
    (previous, next)
}

/// Desktop feel (the web `desktopFeel.ts`): hold the left mouse button and drag a row sideways.
/// A click that never passes the drag threshold still presses the card under the pointer.
pub fn drag_to_scroll(scroll: &ScrolledWindow, strip: &impl IsA<gtk4::Widget>) {
    let gesture = gtk4::GestureDrag::new();
    gesture.set_button(1);
    gesture.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let start = std::rc::Rc::new(std::cell::Cell::new(0.0f64));
    {
        let adjustment = scroll.hadjustment();
        let start = start.clone();
        gesture.connect_drag_begin(move |_, _, _| start.set(adjustment.value()));
    }
    {
        let adjustment = scroll.hadjustment();
        let rtl = strip.direction() == gtk4::TextDirection::Rtl;
        let start = start.clone();
        gesture.connect_drag_update(move |_, offset_x, _| {
            // RTL rows start at their right edge, so the pointer offset has the opposite sign.
            let value = if rtl {
                start.get() + offset_x
            } else {
                start.get() - offset_x
            };
            let page = adjustment.page_size();
            let low = adjustment.lower();
            adjustment.set_value(value.clamp(low, (adjustment.upper() - page).max(low)));
        });
    }
    scroll.add_controller(gesture);
}

/// Width available to a screen's grid: the window width without the collapsed sidebar. The
/// screen's own allocation is not reliable when the grid is built (the page may not be laid out
/// yet), while the window size is known.
pub fn content_width(widget: &impl IsA<gtk4::Widget>) -> i32 {
    widget
        .root()
        .and_then(|root| root.downcast::<gtk4::Window>().ok())
        .map(|window| window.width() - px(crate::gtk_ui::sidebar::COLLAPSED_WIDTH))
        .unwrap_or(2000)
}

/// How many poster columns fit in `content_width` (the web's
/// `repeat(auto-fill, minmax(150px, 1fr))`): the grid then has cell widths of one poster, so the
/// cards sit next to each other with just `spacing` between them.
pub fn grid_columns(content_width: i32, card_width: i32, spacing: i32) -> u32 {
    let width = content_width.max(card_width + spacing);
    (((width + spacing) / (card_width + spacing)).clamp(1, 30)) as u32
}

/// A poster grid. `GtkFlowBox` justifies its children: it stretches every cell to fill the line
/// (posters ended up far apart and wider than their artwork). A `GtkGrid` keeps exact poster-width
/// cells. Column 0 sits at the start edge (right, since the interface is RTL).
///
/// Not homogeneous: homogeneous columns share the full width between them, so a folder with three
/// items gave three window-wide cards. Cards have a fixed poster width, so every column is already
/// the same width; the leftover space stays empty past the last column.
pub fn poster_grid(column_spacing: u32, row_spacing: u32) -> gtk4::Grid {
    let grid = gtk4::Grid::new();
    grid.set_direction(crate::gtk_ui::i18n::text_direction());
    grid.set_column_spacing(column_spacing);
    grid.set_row_spacing(row_spacing);
    grid.set_halign(Align::Fill);
    grid.set_valign(Align::Start);
    grid
}

/// Appends `child` at the next free cell of a `poster_grid` (`columns` per row, row-major).
pub fn grid_append(grid: &gtk4::Grid, child: &impl IsA<gtk4::Widget>, columns: u32) {
    let index = grid.observe_children().n_items();
    let columns = columns.max(1);
    grid.attach(
        child,
        (index % columns) as i32,
        (index / columns) as i32,
        1,
        1,
    );
}

/// Infinite scroll (the web's bottom sentinel): `load_more` runs whenever the viewport is within
/// `margin` pixels of the end. The screen itself decides whether another page exists and no request
/// is already running.
pub fn load_on_scroll(scroll: &ScrolledWindow, margin: f64, load_more: impl Fn() + 'static) {
    let load_more = std::rc::Rc::new(load_more);
    let adjustment = scroll.vadjustment();
    adjustment.connect_value_changed(move |adjustment| {
        let remaining = adjustment.upper() - adjustment.page_size() - adjustment.value();
        if remaining <= margin {
            load_more();
        }
    });
}

/// In RTL the first card lives at the right edge; land there once the row is allocated (a
/// `GtkScrolledWindow` otherwise opens on the leftmost, i.e. last, card).
fn snap_to_start(scroll: &ScrolledWindow) {
    let scroll = scroll.clone();
    // The start edge is the maximum adjustment in RTL and the minimum in LTR: snapping
    // to the maximum unconditionally opened every row at its END in LTR languages
    // (hiding the first cards, e.g. "For You", that the user arranged first).
    let rtl = crate::gtk_ui::i18n::text_direction() == gtk4::TextDirection::Rtl;
    let mut ticks = 0u32;
    gtk4::glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
        ticks += 1;
        let adjustment = scroll.hadjustment();
        if adjustment.upper() > adjustment.page_size() {
            let target = if rtl {
                adjustment.upper() - adjustment.page_size()
            } else {
                adjustment.lower()
            };
            adjustment.set_value(target);
        }
        if ticks >= 20 {
            gtk4::glib::ControlFlow::Break
        } else {
            gtk4::glib::ControlFlow::Continue
        }
    });
}

/// One hero banner: full-width artwork with a readable gradient and the title's actions.
pub fn hero_slide(
    item: &MetaPreview,
    on_open: &std::rc::Rc<dyn Fn(MetaPreview)>,
    on_play: &std::rc::Rc<dyn Fn(MetaPreview)>,
) -> Overlay {
    let overlay = Overlay::new();
    // The web uses 52vh (min 340px); 500px matches a maximised 1080p window closely.
    // Kept in viewport units: the hero fills the screen, it must not grow with the UI scale.
    overlay.set_size_request(-1, 500);
    overlay.set_valign(Align::Start);
    overlay.add_css_class("hero");

    let picture = Picture::new();
    picture.set_content_fit(ContentFit::Cover);
    picture.set_can_shrink(true);
    picture.set_hexpand(true);
    picture.set_vexpand(true);
    picture.add_css_class("hero-art");
    overlay.set_child(Some(&picture));
    // Load each hero slide only when the carousel actually shows it (a stack keeps the other
    // seven unmapped). Fetching eight full-width banners at once made Home start slowly.
    if let Some(url) = item
        .banner
        .as_deref()
        .or(item.landscape_poster.as_deref())
        .or(item.poster.as_deref())
        .map(str::to_string)
    {
        let loaded = std::rc::Rc::new(std::cell::Cell::new(false));
        let weak = picture.downgrade();
        picture.connect_map(move |_| {
            if loaded.replace(true) {
                return;
            }
            if let Some(picture) = weak.upgrade() {
                image_loader::load_image_async(&picture, Some(&url));
            }
        });
    }

    // Smooth fade over the full hero height (not just the bottom label box, which showed a
    // hard horizontal edge).
    let fade = GtkBox::new(Orientation::Vertical, 0);
    fade.add_css_class("hero-fade");
    fade.set_halign(Align::Fill);
    fade.set_valign(Align::Fill);
    fade.set_hexpand(true);
    fade.set_vexpand(true);

    let shade = GtkBox::new(Orientation::Vertical, 10);
    shade.add_css_class("hero-shade");
    shade.set_direction(crate::gtk_ui::i18n::text_direction());
    shade.set_valign(Align::End);
    shade.set_halign(Align::Fill);
    // Without hexpand the long description widens the overlay past the window and is clipped
    // instead of wrapping.
    shade.set_hexpand(true);

    let title = Label::new(Some(&item.name));
    title.add_css_class("hero-title");
    title.set_xalign(crate::gtk_ui::i18n::start_align());
    title.set_halign(Align::Fill);
    title.set_wrap(true);
    // `max-width-chars` is ignored on wrapped labels; `width-chars` caps the natural width so the
    // overlay does not grow past the window (which pushed the title off-screen).
    title.set_width_chars(30);
    shade.append(&title);

    let meta = item
        .release_info
        .clone()
        .or_else(|| item.runtime.clone())
        .unwrap_or_default();
    if !meta.is_empty() {
        let meta = Label::new(Some(&meta));
        meta.add_css_class("hero-meta");
        meta.set_xalign(crate::gtk_ui::i18n::start_align());
        meta.set_halign(Align::Fill);
        shade.append(&meta);
    }

    if let Some(rating) = item
        .imdb_rating
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        let imdb = Label::new(Some(&format!("IMDb {rating}")));
        imdb.add_css_class("hero-imdb");
        imdb.set_xalign(crate::gtk_ui::i18n::start_align());
        imdb.set_halign(Align::Fill);
        shade.append(&imdb);
    }

    // The synopsis lives on the Details screen. The web hero's long line was the one element that
    // reported a huge natural width inside the overlay and clipped the title; keeping the hero to
    // title/meta/ratings/actions avoids that without losing information.

    let actions = GtkBox::new(Orientation::Horizontal, 10);
    actions.set_halign(Align::End);
    actions.set_direction(crate::gtk_ui::i18n::text_direction());
    let play = Button::with_label(&t("▶  تشغيل"));
    play.add_css_class("primary");
    {
        let item = item.clone();
        let on_play = on_play.clone();
        play.connect_clicked(move |_| on_play(item.clone()));
    }
    let details = Button::with_label(&t("التفاصيل"));
    details.add_css_class("secondary");
    {
        let item = item.clone();
        let on_open = on_open.clone();
        details.connect_clicked(move |_| on_open(item.clone()));
    }
    actions.append(&play);
    actions.append(&details);
    shade.append(&actions);

    overlay.add_overlay(&fade);
    overlay.add_overlay(&shade);
    overlay
}

/// The featured carousel: up to 8 titles changing every 8 seconds, with arrows and dots.
pub fn hero_carousel(
    items: &[MetaPreview],
    on_open: &std::rc::Rc<dyn Fn(MetaPreview)>,
    on_play: &std::rc::Rc<dyn Fn(MetaPreview)>,
) -> Overlay {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    let root = Overlay::new();
    root.add_css_class("hero-carousel");
    root.set_size_request(-1, 400);
    root.set_valign(Align::Start);

    let stack = gtk4::Stack::new();
    stack.set_transition_type(gtk4::StackTransitionType::Crossfade);
    stack.set_transition_duration(800);
    for (index, item) in items.iter().enumerate() {
        stack.add_named(
            &hero_slide(item, on_open, on_play),
            Some(&index.to_string()),
        );
    }
    root.set_child(Some(&stack));

    let count = items.len();
    let index = Rc::new(Cell::new(0usize));
    let dots: Rc<RefCell<Vec<Button>>> = Rc::new(RefCell::new(Vec::new()));

    let dots_box = GtkBox::new(Orientation::Horizontal, 8);
    dots_box.add_css_class("hero-dots");
    dots_box.set_halign(Align::End);
    dots_box.set_valign(Align::End);
    dots_box.set_margin_end(40);
    dots_box.set_margin_bottom(34);
    for position in 0..count {
        let dot = Button::new();
        dot.add_css_class("hero-dot");
        if position == 0 {
            dot.add_css_class("active");
            dot.set_size_request(px(34), px(8));
        } else {
            dot.set_size_request(px(8), px(8));
        }
        dot.set_tooltip_text(Some(&(position + 1).to_string()));
        dots.borrow_mut().push(dot.clone());
        dots_box.append(&dot);
    }
    if count > 1 {
        root.add_overlay(&dots_box);
    }

    let show = {
        let stack = stack.clone();
        let dots = dots.clone();
        let index = index.clone();
        Rc::new(move |next: usize| {
            if count == 0 {
                return;
            }
            let next = next % count;
            index.set(next);
            stack.set_visible_child_name(&next.to_string());
            for (position, dot) in dots.borrow().iter().enumerate() {
                if position == next {
                    dot.add_css_class("active");
                    dot.set_size_request(px(34), px(8));
                } else {
                    dot.remove_css_class("active");
                    dot.set_size_request(px(8), px(8));
                }
            }
        })
    };

    if count > 1 {
        let previous = Button::from_icon_name("go-previous-symbolic");
        previous.add_css_class("hero-arrow");
        previous.set_halign(Align::Start);
        previous.set_valign(Align::Center);
        previous.set_margin_start(14);
        {
            let show = show.clone();
            let index = index.clone();
            previous.connect_clicked(move |_| show(index.get().wrapping_sub(1)));
        }
        let next = Button::from_icon_name("go-next-symbolic");
        next.add_css_class("hero-arrow");
        next.set_halign(Align::End);
        next.set_valign(Align::Center);
        next.set_margin_end(18);
        {
            let show = show.clone();
            let index = index.clone();
            next.connect_clicked(move |_| show(index.get() + 1));
        }
        root.add_overlay(&previous);
        root.add_overlay(&next);
        for (position, dot) in dots.borrow().iter().enumerate() {
            let show = show.clone();
            dot.connect_clicked(move |_| show(position));
        }
        // The timer exists only while the carousel is on screen (no leaked sources on reloads).
        let timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
        let start = {
            let show = show.clone();
            let index = index.clone();
            let timer = timer.clone();
            move || {
                if timer.borrow().is_some() {
                    return;
                }
                let show = show.clone();
                let index = index.clone();
                let id = glib::timeout_add_seconds_local(8, move || {
                    show(index.get() + 1);
                    glib::ControlFlow::Continue
                });
                *timer.borrow_mut() = Some(id);
            }
        };
        let stop = {
            let timer = timer.clone();
            move || {
                if let Some(id) = timer.borrow_mut().take() {
                    id.remove();
                }
            }
        };
        {
            let start = start.clone();
            root.connect_map(move |_| start());
        }
        root.connect_unmap(move |_| stop());
    }

    if count > 0 {
        stack.set_visible_child_name("0");
    }
    root
}
