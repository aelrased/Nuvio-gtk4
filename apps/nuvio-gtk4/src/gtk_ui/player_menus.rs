//! The two richer player menus of the web client, ported to GTK4.
//!
//! * Subtitles — the file's tracks plus the addons' subtitles, and a settings tab (delay, sync,
//!   appearance) that never leaves the video.
//! * Image enhancement — quality, effects, colour and smoothness in one popover.

use crate::gtk_ui::i18n::t;
use gdk4::prelude::MonitorExt;
use gio::prelude::ListModelExt;
use gtk4::prelude::*;
use gtk4::{Box as GtkBox, Button, Entry, Label, Orientation, Popover, Scale, ScrolledWindow, Switch};
use nuvio_player::{Enhancement, Motion, Picture, PlayerSnapshot, Track};
use nuvio_store::settings::SubtitleSettings;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

const EFFECT_KEYS: [&str; 5] = ["deblur", "darken", "thin", "denoise", "deband"];
const COLOR_KEYS: [&str; 5] = ["brightness", "contrast", "saturation", "gamma", "hue"];

/// Language name as the player's subtitle groups show it. Codes come from mpv and addons in
/// several shapes (`ara`, `ar`, `ar-EG`, `English`); keep the code when it is not a known one.
pub fn language_label(code: &str) -> String {
    let base = code.split(['-', '_']).next().unwrap_or(code).trim().to_lowercase();
    let (arabic, english) = match base.as_str() {
        "ar" | "ara" => ("العربية", "Arabic"),
        "en" | "eng" => ("الإنجليزية", "English"),
        "fr" | "fre" | "fra" => ("الفرنسية", "French"),
        "de" | "ger" | "deu" => ("الألمانية", "German"),
        "es" | "spa" => ("الإسبانية", "Spanish"),
        "it" | "ita" => ("الإيطالية", "Italian"),
        "pt" | "por" | "pob" => ("البرتغالية", "Portuguese"),
        "ru" | "rus" => ("الروسية", "Russian"),
        "tr" | "tur" => ("التركية", "Turkish"),
        "ja" | "jpn" => ("اليابانية", "Japanese"),
        "ko" | "kor" => ("الكورية", "Korean"),
        "zh" | "chi" | "zho" => ("الصينية", "Chinese"),
        "hi" | "hin" => ("الهندية", "Hindi"),
        "ur" | "urd" => ("الأردية", "Urdu"),
        "fa" | "per" | "fas" => ("الفارسية", "Persian"),
        "he" | "heb" => ("العبرية", "Hebrew"),
        "id" | "ind" => ("الإندونيسية", "Indonesian"),
        "nl" | "dut" | "nld" => ("الهولندية", "Dutch"),
        "pl" | "pol" => ("البولندية", "Polish"),
        "sv" | "swe" => ("السويدية", "Swedish"),
        "da" | "dan" => ("الدانماركية", "Danish"),
        "no" | "nor" => ("النرويجية", "Norwegian"),
        "fi" | "fin" => ("الفنلندية", "Finnish"),
        "el" | "gre" | "ell" => ("اليونانية", "Greek"),
        "th" | "tha" => ("التايلاندية", "Thai"),
        "vi" | "vie" => ("الفيتنامية", "Vietnamese"),
        "ms" | "may" | "msa" => ("الماليزية", "Malay"),
        "und" | "unknown" | "" => ("غير محدد", "Unspecified"),
        _ => return code.to_string(),
    };
    if crate::gtk_ui::i18n::current_code() == "ar" {
        arabic.to_string()
    } else {
        english.to_string()
    }
}

/// Languages from the profile, used to put the wanted subtitles first.
pub fn language_rank(code: &str, preferred: &[String]) -> usize {
    let base = code.split(['-', '_']).next().unwrap_or(code).trim().to_lowercase();
    for (rank, wanted) in preferred.iter().enumerate() {
        let wanted = wanted.split(['-', '_']).next().unwrap_or(wanted).trim().to_lowercase();
        if wanted.is_empty() || ["none", "device", "forced"].contains(&wanted.as_str()) {
            continue;
        }
        if wanted == base {
            return rank;
        }
    }
    for (rank, wanted) in preferred.iter().enumerate() {
        let wanted = wanted.split(['-', '_']).next().unwrap_or(wanted).trim().to_lowercase();
        if wanted == base {
            return 100 + rank;
        }
    }
    if base == "und" || base.is_empty() {
        900
    } else {
        500
    }
}

fn tab_button(label: &str) -> Button {
    let button = Button::with_label(label);
    button.add_css_class("pc-menu-tab");
    button.set_hexpand(true);
    button
}

fn title(text: &str) -> Label {
    let label = Label::new(Some(text));
    label.add_css_class("pc-menu-title");
    label.set_xalign(0.0);
    label
}

fn note(text: &str) -> Label {
    let label = Label::new(Some(text));
    label.add_css_class("pc-menu-note");
    label.set_xalign(0.0);
    label.set_wrap(true);
    label
}

fn row_button(text: &str, hint: Option<&str>) -> Button {
    let button = Button::new();
    button.add_css_class("pc-menu-row");
    let box_ = GtkBox::new(Orientation::Vertical, 1);
    let label = Label::new(Some(text));
    label.add_css_class("pc-menu-row-title");
    label.set_xalign(0.0);
    box_.append(&label);
    if let Some(hint) = hint {
        let small = Label::new(Some(hint));
        small.add_css_class("pc-menu-row-hint");
        small.set_xalign(0.0);
        small.set_wrap(true);
        box_.append(&small);
    }
    button.set_child(Some(&box_));
    button
}

/// How a subtitle row is selected: an mpv track id, an addon option index, or nothing (off).
#[derive(Clone)]
pub enum SubtitleTarget {
    Off,
    Track(String),
    Addon(usize),
}

#[derive(Clone)]
pub struct SubtitleChoice {
    pub label: String,
    pub detail: String,
    pub language: String,
    pub target: SubtitleTarget,
}

#[derive(Clone)]
pub struct SubtitleCallbacks {
    pub delay: Rc<dyn Fn(i64)>,
    pub reset: Rc<dyn Fn()>,
    pub sync_ear: Rc<dyn Fn()>,
    pub sync_reference: Rc<dyn Fn()>,
    pub undo: Rc<dyn Fn()>,
    pub search: Rc<dyn Fn()>,
    pub load: Rc<dyn Fn(usize)>,
    pub track: Rc<dyn Fn(String)>,
    pub style: Rc<dyn Fn(SubtitleSettings)>,
}

#[derive(Clone)]
pub struct SubtitleMenu {
    popover: Popover,
    list_page: GtkBox,
    list_body: GtkBox,
    status: Label,
    delay_label: Label,
    sync_status: Label,
    delay_ms: Rc<Cell<i64>>,
    settings: Rc<RefCell<SubtitleSettings>>,
    embedded: Rc<RefCell<Vec<Track>>>,
    addons: Rc<RefCell<Vec<SubtitleChoice>>>,
    preferred: Rc<RefCell<Vec<String>>>,
    sid: Rc<RefCell<Option<String>>>,
    track_key: Rc<RefCell<String>>,
    style_guard: Rc<Cell<bool>>,
    style_timer: Rc<RefCell<Option<glib::SourceId>>>,
    size_scale: Scale,
    offset_scale: Scale,
    bold_btn: Button,
    outline_btn: Button,
    callbacks: SubtitleCallbacks,
}

impl SubtitleMenu {
    pub fn new(callbacks: SubtitleCallbacks) -> Self {
        let popover = Popover::new();
        popover.add_css_class("player-popover");
        popover.add_css_class("player-menu-popover");
        popover.set_position(gtk4::PositionType::Top);

        let root = GtkBox::new(Orientation::Vertical, 8);
        root.set_width_request(crate::gtk_ui::px(430));

        let tabs = GtkBox::new(Orientation::Horizontal, 4);
        tabs.add_css_class("pc-menu-tabs");
        let list_tab = tab_button(&t("الترجمات"));
        let adjust_tab = tab_button(&t("الضبط"));
        tabs.append(&list_tab);
        tabs.append(&adjust_tab);

        let list_page = GtkBox::new(Orientation::Vertical, 6);
        let list_body = GtkBox::new(Orientation::Vertical, 2);
        let status = note("");
        status.set_visible(false);
        let list_scroll = ScrolledWindow::builder()
            .min_content_width(400)
            .min_content_height(440)
            .max_content_height(620)
            .child(&list_body)
            .build();
        list_page.append(&list_scroll);
        list_page.append(&status);

        let adjust_page = GtkBox::new(Orientation::Vertical, 8);
        adjust_page.append(&title(&t("تأخير الترجمة")));
        let delay_row = GtkBox::new(Orientation::Horizontal, 6);
        delay_row.add_css_class("pc-delay-row");
        let delay_label = Label::new(Some("0.00 s"));
        delay_label.set_hexpand(true);
        let minus = Button::with_label("−0.25 s");
        minus.add_css_class("pc-menu-step");
        let plus = Button::with_label("+0.25 s");
        plus.add_css_class("pc-menu-step");
        let reset_button = Button::with_label(&t("تصفير"));
        reset_button.add_css_class("pc-menu-step");
        delay_row.append(&minus);
        delay_row.append(&delay_label);
        delay_row.append(&plus);
        delay_row.append(&reset_button);
        adjust_page.append(&delay_row);

        let undo_btn = Button::with_label(&t("إلغاء المزامنة"));
        undo_btn.add_css_class("pc-menu-row");
        adjust_page.append(&undo_btn);

        adjust_page.append(&title(&t("مزامنة تلقائية")));
        let ref_sync_btn = Button::with_label(&t("مزامنة مع ترجمة الفيديو"));
        ref_sync_btn.add_css_class("pc-menu-row");
        adjust_page.append(&ref_sync_btn);
        let sync_btn = Button::with_label(&t("مزامنة الترجمة بالصوت"));
        sync_btn.add_css_class("pc-menu-row");
        let sync_status = note("");
        sync_status.set_visible(false);
        adjust_page.append(&sync_btn);
        adjust_page.append(&sync_status);

        adjust_page.append(&title(&t("المظهر")));
        let size_row = slider_row(&t("الحجم"), 6.0, 40.0);
        let offset_row = slider_row(&t("الارتفاع"), 0.0, 200.0);
        let border_row = GtkBox::new(Orientation::Horizontal, 6);
        let bold_btn = Button::with_label(&t("عريض"));
        bold_btn.add_css_class("pc-menu-choice");
        bold_btn.set_hexpand(true);
        let outline_btn = Button::with_label(&t("الحدود"));
        outline_btn.add_css_class("pc-menu-choice");
        outline_btn.set_hexpand(true);
        border_row.append(&bold_btn);
        border_row.append(&outline_btn);
        adjust_page.append(&size_row.0);
        adjust_page.append(&offset_row.0);
        adjust_page.append(&border_row);
        adjust_page.append(&note(&t("الخط والألوان والخلفية من الإعدادات ← الترجمات.")));

        root.append(&tabs);
        root.append(&list_page);
        root.append(&adjust_page);
        adjust_page.set_visible(false);
        popover.set_child(Some(&root));

        let menu = Self {
            popover,
            list_page,
            list_body: list_body.clone(),
            status: status.clone(),
            delay_label: delay_label.clone(),
            sync_status: sync_status.clone(),
            delay_ms: Rc::new(Cell::new(0)),
            settings: Rc::new(RefCell::new(SubtitleSettings::default())),
            embedded: Rc::new(RefCell::new(Vec::new())),
            addons: Rc::new(RefCell::new(Vec::new())),
            preferred: Rc::new(RefCell::new(Vec::new())),
            sid: Rc::new(RefCell::new(None)),
            track_key: Rc::new(RefCell::new(String::new())),
            style_guard: Rc::new(Cell::new(false)),
            style_timer: Rc::new(RefCell::new(None)),
            size_scale: size_row.1.clone(),
            offset_scale: offset_row.1.clone(),
            bold_btn: bold_btn.clone(),
            outline_btn: outline_btn.clone(),
            callbacks,
        };

        {
            let list_page = menu.list_page.clone();
            let adjust_page = adjust_page.clone();
            let list_tab_c = list_tab.clone();
            let adjust_tab_c = adjust_tab.clone();
            let search = menu.callbacks.search.clone();
            list_tab.connect_clicked(move |_| {
                list_page.set_visible(true);
                adjust_page.set_visible(false);
                list_tab_c.add_css_class("active");
                adjust_tab_c.remove_css_class("active");
                search();
            });
        }
        {
            let list_page = menu.list_page.clone();
            let adjust_page = adjust_page.clone();
            let list_tab_c = list_tab.clone();
            let adjust_tab_c = adjust_tab.clone();
            adjust_tab.connect_clicked(move |_| {
                list_page.set_visible(false);
                adjust_page.set_visible(true);
                list_tab_c.remove_css_class("active");
                adjust_tab_c.add_css_class("active");
            });
        }
        list_tab.add_css_class("active");

        {
            let delay = menu.callbacks.delay.clone();
            let ms = menu.delay_ms.clone();
            let label = delay_label.clone();
            let build = move |step: i64| {
                let next = (ms.get() + step).clamp(-60_000, 60_000);
                ms.set(next);
                label.set_text(&format_seconds(next));
                delay(next);
            };
            let minus_build = build.clone();
            minus.connect_clicked(move |_| minus_build(-250));
            plus.connect_clicked(move |_| build(250));
            let reset = menu.callbacks.reset.clone();
            let ms = menu.delay_ms.clone();
            let label = delay_label.clone();
            reset_button.connect_clicked(move |_| {
                ms.set(0);
                label.set_text("0.00 s");
                reset();
            });
        }
        {
            let sync = menu.callbacks.sync_ear.clone();
            sync_btn.connect_clicked(move |_| sync());
            let sync_ref = menu.callbacks.sync_reference.clone();
            ref_sync_btn.connect_clicked(move |_| sync_ref());
            let undo = menu.callbacks.undo.clone();
            undo_btn.connect_clicked(move |_| undo());
        }
        menu.bind_style_controls(&size_row.1, &size_row.2, "font_size_sp");
        menu.bind_style_controls(&offset_row.1, &offset_row.2, "bottom_offset");
        {
            let settings = menu.settings.clone();
            let guard = menu.style_guard.clone();
            let timer = menu.style_timer.clone();
            let style = menu.callbacks.style.clone();
            let btn = menu.bold_btn.clone();
            bold_btn.connect_clicked(move |_| {
                let mut next = settings.borrow().clone();
                next.bold = !next.bold;
                btn.set_label(&(if next.bold { t("عريض ✓") } else { t("عريض") }));
                if !guard.get() {
                    *settings.borrow_mut() = next.clone();
                    schedule_style(&timer, &style, next);
                }
            });
        }
        {
            let settings = menu.settings.clone();
            let guard = menu.style_guard.clone();
            let timer = menu.style_timer.clone();
            let style = menu.callbacks.style.clone();
            let btn = menu.outline_btn.clone();
            outline_btn.connect_clicked(move |_| {
                let mut next = settings.borrow().clone();
                next.outline_enabled = !next.outline_enabled;
                btn.set_label(&(if next.outline_enabled { t("الحدود ✓") } else { t("الحدود") }));
                if !guard.get() {
                    *settings.borrow_mut() = next.clone();
                    schedule_style(&timer, &style, next);
                }
            });
        }
        menu
    }

    pub fn popover(&self) -> &Popover {
        &self.popover
    }

    /// Called when the subtitle menu is opened (button or `S`).
    pub fn popup(&self) {
        self.popover.popup();
        (self.callbacks.search)();
    }

    fn bind_style_controls(&self, scale: &Scale, output: &Label, field: &str) {
        let settings = self.settings.clone();
        let guard = self.style_guard.clone();
        let timer = self.style_timer.clone();
        let style = self.callbacks.style.clone();
        let field = field.to_string();
        let output = output.clone();
        scale.connect_value_changed(move |scale| {
            if guard.get() {
                return;
            }
            let value = scale.value() as i64;
            output.set_text(&value.to_string());
            let mut next = settings.borrow().clone();
            match field.as_str() {
                "font_size_sp" => next.font_size_sp = value,
                "bottom_offset" => next.bottom_offset = value,
                _ => {}
            }
            *settings.borrow_mut() = next.clone();
            schedule_style(&timer, &style, next);
        });
    }

    pub fn set_settings(&self, settings: SubtitleSettings) {
        self.style_guard.set(true);
        self.size_scale.set_value(settings.font_size_sp as f64);
        self.offset_scale.set_value(settings.bottom_offset as f64);
        self.bold_btn.set_label(&(if settings.bold { t("عريض ✓") } else { t("عريض") }));
        self.outline_btn
            .set_label(&(if settings.outline_enabled { t("الحدود ✓") } else { t("الحدود") }));
        *self.settings.borrow_mut() = settings;
        self.style_guard.set(false);
    }

    pub fn set_preferred_languages(&self, preferred: Vec<String>) {
        *self.preferred.borrow_mut() = preferred;
        self.rebuild_list();
    }

    /// Addon subtitles, with `index` addressing the caller's found list.
    pub fn set_addon_choices(&self, choices: Vec<SubtitleChoice>) {
        *self.addons.borrow_mut() = choices;
        self.rebuild_list();
    }

    pub fn set_search_status(&self, text: &str) {
        self.status.set_text(text);
        self.status.set_visible(!text.is_empty());
    }

    pub fn set_sync_status(&self, text: &str) {
        self.sync_status.set_text(text);
        self.sync_status.set_visible(!text.is_empty());
    }

    pub fn set_delay(&self, ms: i64) {
        self.delay_ms.set(ms);
        self.delay_label.set_text(&format_seconds(ms));
    }

    pub fn update(&self, snapshot: &PlayerSnapshot) {
        if snapshot.sub_delay_ms != self.delay_ms.get() {
            self.set_delay(snapshot.sub_delay_ms);
        }
        let key = snapshot
            .tracks
            .iter()
            .filter(|track| track.kind == "sub")
            .map(|track| format!("{}:{}:{}", track.id, track.selected, track.title.as_deref().unwrap_or("")))
            .collect::<Vec<_>>()
            .join("|");
        if key != *self.track_key.borrow() {
            *self.track_key.borrow_mut() = key;
            *self.embedded.borrow_mut() = snapshot
                .tracks
                .iter()
                .filter(|track| track.kind == "sub")
                .cloned()
                .collect();
            *self.sid.borrow_mut() = snapshot.sid.clone();
            self.rebuild_list();
        }
    }

    fn rebuild_list(&self) {
        while let Some(child) = self.list_body.first_child() {
            self.list_body.remove(&child);
        }
        let off = row_button(&t("إيقاف الترجمة"), None);
        {
            let track = self.callbacks.track.clone();
            off.connect_clicked(move |_| track("no".into()));
        }
        self.list_body.append(&off);

        let mut groups: Vec<(String, Vec<(String, String, SubtitleTarget)>)> = Vec::new();
        let add = |language: &str,
                   label: String,
                   detail: String,
                   target: SubtitleTarget,
                   groups: &mut Vec<(String, Vec<(String, String, SubtitleTarget)>)>| {
            let language = if language.trim().is_empty() {
                "und".to_string()
            } else {
                language.to_string()
            };
            if let Some(group) = groups.iter_mut().find(|(code, _)| code == &language) {
                group.1.push((label, detail, target));
            } else {
                groups.push((language, vec![(label, detail, target)]));
            }
        };

        for track in self.embedded.borrow().iter() {
            let label = track
                .title
                .clone()
                .or_else(|| track.lang.clone())
                .unwrap_or_else(|| crate::gtk_ui::i18n::t_fmt("الترجمة {}", &[format!("{}", track.id)]));
            let mut detail = if track.external { t("محمّلة") } else { t("في الملف") };
            if track.forced {
                detail.push_str(&t(" · إجبارية"));
            }
            if let Some(codec) = track.codec.as_deref() {
                if !codec.is_empty() {
                    detail.push_str(" · ");
                    detail.push_str(codec);
                }
            }
            add(
                track.lang.as_deref().unwrap_or("und"),
                label,
                detail,
                SubtitleTarget::Track(track.id.to_string()),
                &mut groups,
            );
        }
        // An addon subtitle already loaded into mpv appears as an external track; don't list it
        // twice — the track row below is the one that can be selected again.
        let loaded: Vec<String> = self
            .embedded
            .borrow()
            .iter()
            .filter(|track| track.external)
            .filter_map(|track| track.title.clone())
            .collect();
        for choice in self.addons.borrow().iter() {
            if loaded.contains(&choice.label) {
                continue;
            }
            add(
                &choice.language,
                choice.label.clone(),
                choice.detail.clone(),
                choice.target.clone(),
                &mut groups,
            );
        }

        let preferred = self.preferred.borrow().clone();
        groups.sort_by(|a, b| {
            language_rank(&a.0, &preferred)
                .cmp(&language_rank(&b.0, &preferred))
                .then_with(|| language_label(&a.0).cmp(&language_label(&b.0)))
        });
        let sid = self.sid.borrow().clone();
        for (language, choices) in groups {
            let header = title(&language_label(&language));
            self.list_body.append(&header);
            for (label, detail, target) in choices {
                let active = match &target {
                    SubtitleTarget::Track(id) => sid.as_deref() == Some(id.as_str()),
                    _ => false,
                };
                let button = row_button(&label, Some(&detail));
                if active {
                    button.add_css_class("active");
                }
                match target {
                    SubtitleTarget::Off => {
                        let track = self.callbacks.track.clone();
                        button.connect_clicked(move |_| track("no".into()));
                    }
                    SubtitleTarget::Track(id) => {
                        let track = self.callbacks.track.clone();
                        button.connect_clicked(move |_| track(id.clone()));
                    }
                    SubtitleTarget::Addon(index) => {
                        let load = self.callbacks.load.clone();
                        button.connect_clicked(move |_| load(index));
                    }
                }
                self.list_body.append(&button);
            }
        }
    }
}

/// Coalesces slider/toggle edits so dragging saves and re-applies the style once, not per frame.
fn schedule_style(
    timer: &Rc<RefCell<Option<glib::SourceId>>>,
    style: &Rc<dyn Fn(SubtitleSettings)>,
    next: SubtitleSettings,
) {
    if let Some(id) = timer.borrow_mut().take() {
        id.remove();
    }
    let timer_for_closure = Rc::clone(timer);
    let style_for_closure = Rc::clone(style);
    let id = glib::timeout_add_local_once(Duration::from_millis(250), move || {
        style_for_closure(next);
        *timer_for_closure.borrow_mut() = None;
    });
    *timer.borrow_mut() = Some(id);
}

fn slider_row(label: &str, min: f64, max: f64) -> (GtkBox, Scale, Label) {
    let row = GtkBox::new(Orientation::Horizontal, 8);
    row.add_css_class("pc-slider-row");
    let name = Label::new(Some(label));
    name.add_css_class("pc-menu-title");
    name.set_width_request(crate::gtk_ui::px(64));
    name.set_xalign(0.0);
    let scale = Scale::with_range(Orientation::Horizontal, min, max, 1.0);
    scale.set_hexpand(true);
    scale.set_draw_value(false);
    let output = Label::new(Some("0"));
    output.set_width_request(crate::gtk_ui::px(28));
    output.add_css_class("pc-menu-note");
    row.append(&name);
    row.append(&scale);
    row.append(&output);
    (row, scale, output)
}

fn format_seconds(ms: i64) -> String {
    format!("{:.2} s", ms as f64 / 1000.0)
}

fn format_party_duration(ms: i64) -> String {
    let total = (ms.max(0) / 1000) as u64;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Callbacks the app shell fills in for the Watch Party panel (the original's PartyPanel
/// actions: start/join by code, leave/end, remove member, host-only, stream sharing,
/// catch-up, watch-with-party, switch media, chat).
#[derive(Clone)]
pub struct PartyCallbacks {
    pub refresh: Rc<dyn Fn()>,
    pub create: Rc<dyn Fn()>,
    pub join: Rc<dyn Fn(String)>,
    pub preview: Rc<dyn Fn(String)>,
    pub leave: Rc<dyn Fn()>,
    pub end: Rc<dyn Fn()>,
    pub remove: Rc<dyn Fn(String)>,
    pub host_only: Rc<dyn Fn(bool)>,
    pub sharing: Rc<dyn Fn(bool)>,
    pub catch_up: Rc<dyn Fn()>,
    pub watch_with_party: Rc<dyn Fn()>,
    pub switch_media: Rc<dyn Fn()>,
    pub send_chat: Rc<dyn Fn(String)>,
    pub retry_chat: Rc<dyn Fn(String)>,
    pub chat_open: Rc<dyn Fn(bool)>,
}

/// Everything the panel needs to draw one frame; rebuilt only when the signature changes.
pub struct PartyPanelView {
    pub party: Option<nuvio_app::services::party::ActiveParty>,
    pub busy: bool,
    pub can_start: bool,
    pub supported: bool,
    pub messages: Vec<nuvio_app::services::party::PartyChatMessage>,
    pub behind_ms: Option<i64>,
    pub current_key: Option<String>,
    pub current_title: Option<String>,
    pub can_share: bool,
    pub preview_text: Option<String>,
    pub message: Option<String>,
}

impl PartyPanelView {
    fn signature(&self) -> String {
        let party_sig = self.party.as_ref().map(|party| {
            format!(
                "{}|{}|{}|{}|{}|{}|{}|{:?}",
                party.id,
                party.code,
                party.host_only,
                party.sharing,
                party.connected,
                party.media.key(),
                party
                    .members
                    .iter()
                    .map(|m| m.id.clone())
                    .collect::<Vec<_>>()
                    .join(","),
                party
                    .presence
                    .iter()
                    .map(|(k, v)| (k.clone(), v.status, v.media_key.clone()))
                    .collect::<Vec<_>>()
            )
        });
        format!(
            "{party_sig:?}|{}|{}|{}|{}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
            self.busy,
            self.can_start,
            self.supported,
            self.messages.len(),
            self.messages.last().map(|m| (m.id, m.status)),
            self.behind_ms,
            self.current_key,
            self.can_share,
            self.preview_text,
            self.message,
        )
    }
}

/// The Watch Party panel (original `PartyPanel`): start/join page, room page with members
/// and controls, and the chat page.
#[derive(Clone)]
pub struct PartyPanel {
    popover: Popover,
    tabs: GtkBox,
    party_tab: Button,
    chat_tab: Button,
    start_box: GtkBox,
    party_box: GtkBox,
    chat_box: GtkBox,
    start_btn: Button,
    signin_note: Label,
    unavailable_note: Label,
    join_entry: Entry,
    join_btn: Button,
    preview_label: Label,
    start_message: Label,
    code_label: Label,
    seats_label: Label,
    status_label: Label,
    now_watching_label: Label,
    watch_btn: Button,
    switch_btn: Button,
    behind_row: GtkBox,
    behind_label: Label,
    catch_up_btn: Button,
    members_box: GtkBox,
    host_only_switch: Switch,
    share_switch: Switch,
    share_note: Label,
    leave_btn: Button,
    end_btn: Button,
    chat_send_btn: Button,
    chat_list: GtkBox,
    chat_scroll: ScrolledWindow,
    chat_entry: Entry,
    show_chat: Rc<Cell<bool>>,
    signature: Rc<RefCell<String>>,
    callbacks: PartyCallbacks,
}

impl PartyPanel {
    pub fn new(parent: &Button, callbacks: PartyCallbacks) -> Self {
        let popover = Popover::new();
        popover.add_css_class("player-popover");
        popover.add_css_class("player-menu-popover");
        popover.set_position(gtk4::PositionType::Top);
        popover.set_parent(parent);

        let root = GtkBox::new(Orientation::Vertical, 8);
        root.set_width_request(crate::gtk_ui::px(430));

        let tabs = GtkBox::new(Orientation::Horizontal, 4);
        tabs.add_css_class("pc-menu-tabs");
        let party_tab = tab_button(&t("حفلة مشاهدة"));
        let chat_tab = tab_button(&t("الدردشة"));
        tabs.append(&party_tab);
        tabs.append(&chat_tab);
        tabs.set_visible(false);
        root.append(&tabs);

        // Start page: no party yet.
        let start_box = GtkBox::new(Orientation::Vertical, 8);
        start_box.append(&title(&t("شاهدوا معاً")));
        let desc = note(&t("ادعُ أصدقاءك. يشغّل كل واحد من مصادره ويبقى الجميع متزامنين."));
        start_box.append(&desc);
        let experimental = note(&t("الحفلات المشتركة تجريبية وقد لا تعمل كما هو متوقع."));
        experimental.add_css_class("muted");
        start_box.append(&experimental);
        let signin_note = note(&t("سجّل الدخول لحساب Nuvio لاستخدام الحفلات."));
        signin_note.add_css_class("error-text");
        start_box.append(&signin_note);
        let unavailable_note = note(&t("الحفلات المشتركة غير متاحة حالياً."));
        unavailable_note.add_css_class("error-text");
        start_box.append(&unavailable_note);
        let start_btn = Button::with_label(&t("بدء حفلة مشاهدة"));
        start_btn.add_css_class("primary");
        start_btn.add_css_class("pc-menu-row");
        start_box.append(&start_btn);
        start_box.append(&title(&t("انضم إلى حفلة مشاهدة")));
        let join_desc = note(&t("أدخل الرمز المكوّن من 6 أحرف الذي شاركه صديقك."));
        start_box.append(&join_desc);
        let join_entry = Entry::new();
        join_entry.set_placeholder_text(Some("ABC234"));
        join_entry.set_max_length(12);
        start_box.append(&join_entry);
        let preview_label = note("");
        preview_label.set_visible(false);
        start_box.append(&preview_label);
        let join_btn = Button::with_label(&t("انضمام"));
        join_btn.add_css_class("pc-menu-row");
        start_box.append(&join_btn);
        let start_message = note("");
        start_message.set_visible(false);
        start_box.append(&start_message);
        root.append(&start_box);

        // Party page: room details and controls.
        let party_box = GtkBox::new(Orientation::Vertical, 8);
        let code_row = GtkBox::new(Orientation::Horizontal, 8);
        let code_label = Label::new(None);
        code_label.set_hexpand(true);
        code_label.set_xalign(crate::gtk_ui::i18n::start_align());
        let copy_btn = Button::with_label(&t("نسخ الدعوة"));
        copy_btn.add_css_class("pc-menu-step");
        code_row.append(&code_label);
        code_row.append(&copy_btn);
        party_box.append(&code_row);
        let seats_label = Label::new(None);
        seats_label.add_css_class("muted");
        seats_label.set_xalign(crate::gtk_ui::i18n::start_align());
        party_box.append(&seats_label);
        let status_label = note("");
        status_label.set_visible(false);
        party_box.append(&status_label);
        let now_watching_label = note("");
        now_watching_label.set_visible(false);
        party_box.append(&now_watching_label);
        let watch_btn = Button::with_label(&t("مشاهدة مع الحفلة"));
        watch_btn.add_css_class("primary");
        watch_btn.add_css_class("pc-menu-row");
        party_box.append(&watch_btn);
        let switch_btn = Button::with_label(&t("تبديل الحفلة إلى هذا العنوان"));
        switch_btn.add_css_class("pc-menu-row");
        party_box.append(&switch_btn);
        let behind_row = GtkBox::new(Orientation::Horizontal, 8);
        let behind_label = Label::new(None);
        behind_label.set_hexpand(true);
        behind_label.set_xalign(crate::gtk_ui::i18n::start_align());
        let catch_up_btn = Button::with_label(&t("اللحاق بالحفلة"));
        catch_up_btn.add_css_class("primary");
        behind_row.append(&behind_label);
        behind_row.append(&catch_up_btn);
        behind_row.set_visible(false);
        party_box.append(&behind_row);
        let members_box = GtkBox::new(Orientation::Vertical, 4);
        party_box.append(&members_box);
        let host_only_switch = Switch::new();
        party_box.append(&switch_row(&t("أتحكم بالتشغيل وحدي"), &host_only_switch));
        let host_only_desc = note(&t("يمكن للآخرين إيقاف التشغيل أو الرجوع لأنفسهم."));
        party_box.append(&host_only_desc);
        let share_switch = Switch::new();
        party_box.append(&switch_row(&t("مشاركة مصدري"), &share_switch));
        let share_desc = note(&t("يمكن للأصدقاء تشغيل رابطك بدل اختيار مصدرهم. قد يتضمن مفتاح الديبريد الخاص بك."));
        party_box.append(&share_desc);
        let share_note = note(&t("هذا المصدر لا يمكن مشاركته."));
        share_note.add_css_class("muted");
        party_box.append(&share_note);
        let leave_btn = Button::with_label(&t("مغادرة الحفلة"));
        leave_btn.add_css_class("pc-menu-row");
        party_box.append(&leave_btn);
        let end_btn = Button::with_label(&t("إنهاء للجميع"));
        end_btn.add_css_class("pc-menu-row");
        party_box.append(&end_btn);
        party_box.set_visible(false);
        root.append(&party_box);

        // Chat page.
        let chat_box = GtkBox::new(Orientation::Vertical, 8);
        let chat_list = GtkBox::new(Orientation::Vertical, 6);
        let chat_scroll = ScrolledWindow::builder()
            .min_content_height(300)
            .max_content_height(420)
            .child(&chat_list)
            .build();
        chat_box.append(&chat_scroll);
        let chat_send_row = GtkBox::new(Orientation::Horizontal, 8);
        let chat_entry = Entry::new();
        chat_entry.set_hexpand(true);
        chat_entry.set_placeholder_text(Some(&t("رسالة")));
        let chat_send_btn = Button::with_label(&t("إرسال"));
        chat_send_btn.add_css_class("primary");
        chat_send_row.append(&chat_entry);
        chat_send_row.append(&chat_send_btn);
        chat_box.append(&chat_send_row);
        chat_box.set_visible(false);
        root.append(&chat_box);

        popover.set_child(Some(&root));

        let panel = Self {
            popover,
            tabs,
            party_tab,
            chat_tab,
            start_box,
            party_box,
            chat_box,
            start_btn,
            signin_note,
            unavailable_note,
            join_entry: join_entry.clone(),
            join_btn,
            preview_label,
            start_message,
            code_label,
            seats_label,
            status_label,
            now_watching_label,
            watch_btn,
            switch_btn,
            behind_row,
            behind_label,
            catch_up_btn,
            members_box,
            host_only_switch: host_only_switch.clone(),
            share_switch: share_switch.clone(),
            share_note,
            leave_btn: leave_btn.clone(),
            end_btn: end_btn.clone(),
            chat_send_btn: chat_send_btn.clone(),
            chat_list,
            chat_scroll,
            chat_entry: chat_entry.clone(),
            show_chat: Rc::new(Cell::new(false)),
            signature: Rc::new(RefCell::new(String::new())),
            callbacks: callbacks.clone(),
        };

        panel.start_btn.connect_clicked({
            let callbacks = panel.callbacks.clone();
            move |_| (callbacks.create)()
        });
        panel.join_btn.connect_clicked({
            let entry = panel.join_entry.clone();
            let callbacks = panel.callbacks.clone();
            move |_| (callbacks.join)(entry.text().to_string())
        });
        panel.join_entry.connect_changed({
            let callbacks = panel.callbacks.clone();
            move |entry| {
                let text = entry.text().to_string();
                if nuvio_app::services::party::is_valid_party_code(&text) {
                    (callbacks.preview)(text);
                }
            }
        });
        panel.copy_btn_connect(&copy_btn);
        panel.watch_btn.connect_clicked({
            let callbacks = panel.callbacks.clone();
            move |_| (callbacks.watch_with_party)()
        });
        panel.switch_btn.connect_clicked({
            let callbacks = panel.callbacks.clone();
            move |_| (callbacks.switch_media)()
        });
        panel.catch_up_btn.connect_clicked({
            let callbacks = panel.callbacks.clone();
            move |_| (callbacks.catch_up)()
        });
        panel.leave_btn.connect_clicked({
            let callbacks = panel.callbacks.clone();
            move |_| (callbacks.leave)()
        });
        panel.end_btn.connect_clicked({
            let callbacks = panel.callbacks.clone();
            move |_| (callbacks.end)()
        });
        panel.host_only_switch.connect_state_set({
            let callbacks = panel.callbacks.clone();
            move |_, active| {
                (callbacks.host_only)(active);
                glib::Propagation::Proceed
            }
        });
        panel.share_switch.connect_state_set({
            let callbacks = panel.callbacks.clone();
            move |_, active| {
                (callbacks.sharing)(active);
                glib::Propagation::Proceed
            }
        });
        panel.chat_send_btn.connect_clicked({
            let entry = panel.chat_entry.clone();
            let callbacks = panel.callbacks.clone();
            move |_| {
                let text = entry.text().to_string();
                if !text.trim().is_empty() {
                    (callbacks.send_chat)(text);
                    entry.set_text("");
                }
            }
        });
        panel.chat_entry.connect_activate({
            let entry = panel.chat_entry.clone();
            let callbacks = panel.callbacks.clone();
            move |_| {
                let text = entry.text().to_string();
                if !text.trim().is_empty() {
                    (callbacks.send_chat)(text);
                    entry.set_text("");
                }
            }
        });
        panel.party_tab.connect_clicked({
            let show_chat = panel.show_chat.clone();
            let callbacks = panel.callbacks.clone();
            move |_| {
                show_chat.set(false);
                (callbacks.chat_open)(false);
                (callbacks.refresh)();
            }
        });
        panel.chat_tab.connect_clicked({
            let show_chat = panel.show_chat.clone();
            let callbacks = panel.callbacks.clone();
            move |_| {
                show_chat.set(true);
                (callbacks.chat_open)(true);
                (callbacks.refresh)();
            }
        });
        panel.popover.connect_closed({
            let callbacks = panel.callbacks.clone();
            move |_| (callbacks.chat_open)(false)
        });
        panel
    }

    fn copy_btn_connect(&self, copy_btn: &Button) {
        // The invite text is rebuilt from the current code label at click time via the
        // stored code in the signature-less label (formatted "ABC 234").
        let code_label = self.code_label.clone();
        copy_btn.connect_clicked(move |_| {
            let formatted = code_label.text().to_string();
            let code = nuvio_app::services::party::normalize_party_code(&formatted);
            if code.is_empty() {
                return;
            }
            let link = nuvio_app::services::party::party_invite_link(&code);
            if let Some(display) = gdk4::Display::default() {
                display.clipboard().set_text(&crate::gtk_ui::i18n::t_fmt("انضم إلى حفلة مشاهدة Nuvio بالكود {}\n{}", &[format!("{}", nuvio_app::services::party::format_party_code(&code)), format!("{}", link)]));
            }
        });
    }

    pub fn popover(&self) -> &Popover {
        &self.popover
    }

    pub fn popup(&self) {
        self.popover.popup();
        (self.callbacks.refresh)();
    }

    pub fn popdown(&self) {
        self.popover.popdown();
    }

    pub fn is_visible(&self) -> bool {
        self.popover.is_visible()
    }

    pub fn set_view(&self, view: &PartyPanelView) {
        let signature = view.signature();
        if *self.signature.borrow() == signature {
            return;
        }
        *self.signature.borrow_mut() = signature;

        let in_party = view.party.is_some();
        self.tabs.set_visible(in_party);
        self.start_box.set_visible(!in_party);
        let show_chat = in_party && self.show_chat.get();
        self.party_box.set_visible(in_party && !show_chat);
        self.chat_box.set_visible(show_chat);
        self.party_tab.set_active_class(show_chat);
        self.chat_tab.set_active_class(show_chat);

        self.start_btn.set_sensitive(view.can_start && view.supported && !view.busy);
        self.signin_note.set_visible(!view.can_start);
        self.unavailable_note.set_visible(!view.supported);
        self.join_btn.set_sensitive(!view.busy);
        match &view.preview_text {
            Some(text) => {
                self.preview_label.set_text(text);
                self.preview_label.set_visible(true);
            }
            None => self.preview_label.set_visible(false),
        }
        match &view.message {
            Some(text) => {
                self.start_message.set_text(text);
                self.start_message.set_visible(true);
                self.status_label.set_text(text);
                self.status_label.set_visible(true);
            }
            None => {
                self.start_message.set_visible(false);
                self.status_label.set_visible(false);
            }
        }

        let Some(party) = &view.party else { return };
        self.code_label.set_text(&nuvio_app::services::party::format_party_code(&party.code));
        self.seats_label.set_text(&crate::gtk_ui::i18n::t_fmt("{} من {} مقاعد", &[format!("{}", party.members.len()), format!("{}", party.max_members)]));

        let synced = view.current_key.as_deref() == Some(party.media.key().as_str());
        let watch_visible = !synced;
        self.now_watching_label.set_visible(watch_visible);
        if watch_visible {
            self.now_watching_label.set_text(&crate::gtk_ui::i18n::t_fmt("الحفلة تشاهد {}", &[format!("{}", party.media.title)]));
        }
        self.watch_btn.set_visible(watch_visible);
        self.switch_btn.set_visible(party.is_host() && !synced && view.current_key.is_some());
        if let Some(title) = &view.current_title {
            if party.is_host() && !synced {
                self.switch_btn.set_label(&crate::gtk_ui::i18n::t_fmt("تبديل الحفلة إلى {}", &[format!("{}", title)]));
            }
        }

        match view.behind_ms {
            Some(behind) => {
                self.behind_row.set_visible(true);
                self.behind_label.set_text(&crate::gtk_ui::i18n::t_fmt("أنت متأخر {} عن الحفلة", &[format!("{}", format_party_duration(behind))]));
            }
            None => self.behind_row.set_visible(false),
        }

        clear_box(&self.members_box);
        for member in &party.members {
            let row = GtkBox::new(Orientation::Horizontal, 8);
            let mut name = member.display_name.clone();
            if member.id == party.member_id {
                name.push_str(&format!(" ({})", t("أنت")));
            }
            if party.host_member_id.as_deref() == Some(member.id.as_str()) {
                name.push_str(&format!(" ({})", t("المضيف")));
            }
            let name_label = Label::new(Some(&name));
            name_label.set_hexpand(true);
            name_label.set_xalign(crate::gtk_ui::i18n::start_align());
            row.append(&name_label);
            let status_text = member_status_text(party, member);
            let status_label = Label::new(Some(&status_text));
            status_label.add_css_class("muted");
            row.append(&status_label);
            if party.is_host() && member.id != party.member_id {
                let remove_btn = Button::with_label(&t("إزالة"));
                remove_btn.add_css_class("pc-menu-step");
                let callbacks = self.callbacks.clone();
                let member_id = member.id.clone();
                let member_name = member.display_name.clone();
                remove_btn.connect_clicked(move |btn| {
                    confirm_remove(btn, &member_name, callbacks.remove.clone(), member_id.clone());
                });
                row.append(&remove_btn);
            }
            self.members_box.append(&row);
        }

        self.host_only_switch.set_sensitive(party.is_host());
        self.host_only_switch.set_active(party.host_only);
        self.share_switch.set_sensitive(party.is_host() && view.can_share);
        self.share_switch.set_active(party.sharing);
        self.share_note.set_visible(party.is_host() && !view.can_share);
        self.leave_btn.set_visible(true);
        self.end_btn.set_visible(party.is_host());

        clear_box(&self.chat_list);
        for message in &view.messages {
            let row = GtkBox::new(Orientation::Vertical, 1);
            let who = if message.mine {
                format!("{} ({})", message.name, t("أنت"))
            } else {
                message.name.clone()
            };
            let head = Label::new(Some(&who));
            head.add_css_class("pc-menu-title");
            head.set_xalign(crate::gtk_ui::i18n::start_align());
            row.append(&head);
            let body = Label::new(Some(&message.body));
            body.set_wrap(true);
            body.set_xalign(crate::gtk_ui::i18n::start_align());
            row.append(&body);
            if message.status == nuvio_app::services::party::PartyChatStatus::Failed {
                let retry = Button::with_label(&t("لم تُرسل. انقر لإعادة المحاولة"));
                retry.add_css_class("pc-menu-step");
                let callbacks = self.callbacks.clone();
                let key = message.key.clone();
                retry.connect_clicked(move |_| (callbacks.retry_chat)(key.clone()));
                row.append(&retry);
            }
            self.chat_list.append(&row);
        }
        if show_chat {
            let adjustment = self.chat_scroll.vadjustment();
            adjustment.set_value(adjustment.upper());
        }
    }
}

fn clear_box(container: &GtkBox) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

fn member_status_text(
    party: &nuvio_app::services::party::ActiveParty,
    member: &nuvio_app::services::party::PartyMember,
) -> String {
    use nuvio_app::services::party::PartyMemberStatus;
    let Some(presence) = party.presence.get(&member.id) else {
        return t("غير متصل");
    };
    match presence.status {
        PartyMemberStatus::Ready => t("يشاهد"),
        PartyMemberStatus::Buffering => t("يخزّن مؤقتاً"),
        PartyMemberStatus::Loading => t("يحمّل"),
        PartyMemberStatus::Behind => t("متأخر"),
        PartyMemberStatus::Browsing => {
            if presence.media_key.as_deref() == Some(party.media.key().as_str()) {
                t("يختار مصدراً")
            } else {
                t("يشاهد شيئاً آخر")
            }
        }
    }
}

trait SetActiveClass {
    fn set_active_class(&self, active: bool);
}

impl SetActiveClass for Button {
    fn set_active_class(&self, active: bool) {
        if active {
            self.add_css_class("active");
        } else {
            self.remove_css_class("active");
        }
    }
}

fn switch_row(label: &str, switch: &Switch) -> GtkBox {
    let row = GtkBox::new(Orientation::Horizontal, 8);
    let name = Label::new(Some(label));
    name.set_hexpand(true);
    name.set_xalign(crate::gtk_ui::i18n::start_align());
    row.append(&name);
    row.append(switch);
    row
}

fn confirm_remove(
    btn: &Button,
    name: &str,
    remove: Rc<dyn Fn(String)>,
    member_id: String,
) {
    let dialog = gtk4::AlertDialog::builder()
        .modal(true)
        .message(crate::gtk_ui::i18n::t_fmt("إزالة {}؟", &[format!("{}", name)]))
        .detail(&t("لن يتمكن من الانضمام إلى هذه الحفلة مجدداً."))
        .buttons([t("إلغاء"), t("إزالة")])
        .default_button(0)
        .cancel_button(0)
        .build();
    let window = btn.root().and_then(|root| root.downcast::<gtk4::Window>().ok());
    dialog.choose(window.as_ref(), None::<&gtk4::gio::Cancellable>, move |result| {
        if let Ok(choice) = result {
            if choice == 1 {
                remove(member_id.clone());
            }
        }
    });
}

#[derive(Clone)]
pub struct EnhanceCallbacks {
    pub command: Rc<dyn Fn(EnhanceCommand)>,
}

/// Small wrapper so the menu can send both `PlayerCommand` and plain closures without depending on
/// the app shell.
#[derive(Clone)]
pub enum EnhanceCommand {
    Enhancement(Enhancement),
    Motion(Motion),
    Picture(Picture),
    Compare(bool),
}

#[derive(Clone)]
pub struct EnhanceMenu {
    button: Button,
    popover: Popover,
    picture: Rc<RefCell<Picture>>,
    enhancement: Rc<Cell<Enhancement>>,
    motion: Rc<Cell<Motion>>,
    chosen_enhancement: Rc<Cell<Option<Enhancement>>>,
    chosen_motion: Rc<Cell<Option<Motion>>>,
    quality_buttons: Vec<(Enhancement, Button)>,
    motion_buttons: Vec<(Motion, Button)>,
    effect_buttons: Vec<([Button; 4], String)>,
    preset_buttons: Vec<(usize, Button)>,
    color_sliders: Vec<(Scale, Label, &'static str)>,
    fps_label: Label,
    compare_btn: Button,
    updating: Rc<Cell<bool>>,
    slider_active: Rc<Cell<bool>>,
    slider_timer: Rc<RefCell<Option<glib::SourceId>>>,
    callbacks: EnhanceCallbacks,
}

impl EnhanceMenu {
    pub fn new(callbacks: EnhanceCallbacks) -> Self {
        let button = Button::from_icon_name("applications-graphics-symbolic");
        button.add_css_class("pc-btn");
        button.set_tooltip_text(Some(&t("تحسين الصورة")));
        let popover = Popover::new();
        popover.add_css_class("player-popover");
        popover.add_css_class("player-menu-popover");
        popover.set_position(gtk4::PositionType::Top);
        popover.set_parent(&button);

        let root = GtkBox::new(Orientation::Vertical, 8);
        root.set_width_request(crate::gtk_ui::px(440));
        let tabs = GtkBox::new(Orientation::Horizontal, 4);
        tabs.add_css_class("pc-menu-tabs");
        let tab_defs = [
            (t("الجودة"), 0usize),
            (t("التأثيرات"), 1),
            (t("اللون"), 2),
            (t("السلاسة"), 3),
        ];
        let mut tab_buttons = Vec::new();
        for (label, _) in tab_defs {
            let tab = tab_button(&label);
            tabs.append(&tab);
            tab_buttons.push(tab);
        }

        let quality_page = GtkBox::new(Orientation::Vertical, 4);
        let effects_page = GtkBox::new(Orientation::Vertical, 4);
        let color_page = GtkBox::new(Orientation::Vertical, 6);
        let motion_page = GtkBox::new(Orientation::Vertical, 4);
        let pages = [quality_page.clone(), effects_page.clone(), color_page.clone(), motion_page.clone()];

        let mut quality_buttons = Vec::new();
        let quality_defs = [
            (
                Enhancement::Off,
                t("إيقاف"),
                t("الصورة الأصلية"),
            ),
            (Enhancement::Movies, t("أفلام ومسلسلات"), t("يزيل الحزم من التدرّجات ويحسّن HDR على الشاشات العادية")),
            (Enhancement::AnimeFast, t("أنمي سريع"), t("شبكات Anime4K خفيفة")),
            (Enhancement::AnimeQuality, t("جودة الأنمي"), t("شبكات Anime4K كبيرة، تتطلب بطاقة رسومية")),
        ];
        for (level, label, hint) in quality_defs {
            let button = row_button(&label, Some(&hint));
            quality_page.append(&button);
            quality_buttons.push((level, button));
        }

        let effect_defs = [
            ("deblur", t("الحدة"), t("يزيل الضبابية دون هالة")),
            ("darken", t("تعقيق الخطوط"), t("حواف أوضح")),
            ("thin", t("تحسين الخطوط"), t("خطوط أنحف")),
            ("denoise", t("تقليل الضوضاء"), t("ينظّف الحبيبات والضغط")),
            ("deband", t("تنعيم التدرجات"), t("يزيل نطاقات الألوان في السماء والظلال")),
        ];
        let mut effect_buttons = Vec::new();
        for (key, label, hint) in effect_defs {
            effects_page.append(&title(&label));
            effects_page.append(&note(&hint));
            let row = GtkBox::new(Orientation::Horizontal, 4);
            let mut buttons = [Button::new(), Button::new(), Button::new(), Button::new()];
            for (index, button) in buttons.iter_mut().enumerate() {
                button.set_label(&match index { 0 => t("لا"), 1 => t("خفيف"), 2 => t("متوسط"), _ => t("قوي") });
                button.add_css_class("pc-menu-choice");
                button.set_hexpand(true);
                row.append(button);
            }
            effects_page.append(&row);
            effect_buttons.push((buttons, key.to_string()));
        }
        let reset_effects = Button::with_label(&t("إعادة ضبط التأثيرات"));
        reset_effects.add_css_class("pc-menu-wide");
        effects_page.append(&reset_effects);

        let preset_defs = [
            (t("طبيعي"), [0, 0, 0, 0, 0]),
            (t("زاهي"), [0, 6, 16, 0, 0]),
            (t("سينما"), [-2, 8, -4, -3, 0]),
            (t("المشاهد الداكنة"), [4, 2, 2, 10, 0]),
        ];
        let presets_row = GtkBox::new(Orientation::Horizontal, 4);
        let mut preset_buttons = Vec::new();
        for (index, (label, _)) in preset_defs.iter().enumerate() {
            let button = Button::with_label(&label);
            button.add_css_class("pc-menu-choice");
            button.set_hexpand(true);
            presets_row.append(&button);
            preset_buttons.push((index, button));
        }
        color_page.append(&presets_row);
        let color_labels = [t("السطوع"), t("التباين"), t("التشبع"), t("جاما"), t("درجة اللون")];
        let mut color_sliders = Vec::new();
        for (index, label) in color_labels.iter().enumerate() {
            let (row, scale, output) = slider_row(label, -50.0, 50.0);
            color_page.append(&row);
            color_sliders.push((scale, output, COLOR_KEYS[index]));
        }

        let motion_defs = [
            (Motion::Off, t("أصلي"), t("كما جاء الفيديو (عادةً 24 إطاراً)")),
            (Motion::Steady, t("ثابت"), t("يوائم إيقاع الشاشة مع الحفاظ على مظهر الأنمي")),
            (Motion::Fluid, t("سلس"), t("يمزج الإطارات حتى معدل الشاشة؛ قد يترك أثراً")),
        ];
        let mut motion_buttons = Vec::new();
        for (mode, label, hint) in motion_defs {
            let button = row_button(&label, Some(&hint));
            motion_page.append(&button);
            motion_buttons.push((mode, button));
        }
        let fps_label = note(&t("معدل الإطارات: —"));
        motion_page.append(&fps_label);

        let compare_btn = Button::with_label(&t("اضغط مطولاً للمقارنة بالصورة الأصلية"));
        compare_btn.add_css_class("pc-menu-wide");
        root.append(&tabs);
        for page in &pages {
            root.append(page);
        }
        root.append(&compare_btn);
        popover.set_child(Some(&root));

        let menu = Self {
            button: button.clone(),
            popover,
            picture: Rc::new(RefCell::new(Picture::default())),
            enhancement: Rc::new(Cell::new(Enhancement::Off)),
            motion: Rc::new(Cell::new(Motion::Off)),
            chosen_enhancement: Rc::new(Cell::new(None)),
            chosen_motion: Rc::new(Cell::new(None)),
            quality_buttons,
            motion_buttons,
            effect_buttons,
            preset_buttons,
            color_sliders,
            fps_label: fps_label.clone(),
            compare_btn: compare_btn.clone(),
            updating: Rc::new(Cell::new(false)),
            slider_active: Rc::new(Cell::new(false)),
            slider_timer: Rc::new(RefCell::new(None)),
            callbacks,
        };

        for (index, tab) in tab_buttons.iter().enumerate() {
            let pages = pages.clone();
            let tab_buttons = tab_buttons.clone();
            let tab_c = tab.clone();
            tab.connect_clicked(move |_| {
                for (i, page) in pages.iter().enumerate() {
                    page.set_visible(i == index);
                    if i == index {
                        tab_buttons[i].add_css_class("active");
                    } else {
                        tab_buttons[i].remove_css_class("active");
                    }
                }
                let _ = &tab_c;
            });
        }
        tab_buttons[0].add_css_class("active");
        for (_, page) in pages.iter().enumerate().skip(1) {
            page.set_visible(false);
        }

        for (level, button) in &menu.quality_buttons {
            let command = menu.callbacks.command.clone();
            let current = menu.enhancement.clone();
            let chosen = menu.chosen_enhancement.clone();
            let level = *level;
            let buttons = menu.quality_buttons.clone();
            button.connect_clicked(move |_| {
                current.set(level);
                chosen.set(Some(level));
                for (value, other) in &buttons {
                    if *value == level {
                        other.add_css_class("active");
                    } else {
                        other.remove_css_class("active");
                    }
                }
                if std::env::var_os("NUVIO_GTK_DIAG").is_some() {
                    eprintln!("[gtk4] enhance: set enhancement {level:?}");
                }
                command(EnhanceCommand::Enhancement(level));
            });
        }
        for (mode, button) in &menu.motion_buttons {
            let command = menu.callbacks.command.clone();
            let current = menu.motion.clone();
            let chosen = menu.chosen_motion.clone();
            let mode = *mode;
            let buttons = menu.motion_buttons.clone();
            button.connect_clicked(move |_| {
                current.set(mode);
                chosen.set(Some(mode));
                for (value, other) in &buttons {
                    if *value == mode {
                        other.add_css_class("active");
                    } else {
                        other.remove_css_class("active");
                    }
                }
                if std::env::var_os("NUVIO_GTK_DIAG").is_some() {
                    eprintln!("[gtk4] enhance: set motion {mode:?}");
                }
                command(EnhanceCommand::Motion(mode));
            });
        }
        for (buttons, key) in &menu.effect_buttons {
            for (level, button) in buttons.iter().enumerate() {
                let command = menu.callbacks.command.clone();
                let picture = menu.picture.clone();
                let key = key.clone();
                let buttons = buttons.clone();
                button.connect_clicked(move |_| {
                    let mut next = *picture.borrow();
                    set_picture_field(&mut next, &key, level as i64);
                    *picture.borrow_mut() = next;
                    for (i, b) in buttons.iter().enumerate() {
                        if i == level {
                            b.add_css_class("active");
                        } else {
                            b.remove_css_class("active");
                        }
                    }
                    command(EnhanceCommand::Picture(next));
                });
            }
        }
        {
            let command = menu.callbacks.command.clone();
            let picture = menu.picture.clone();
            let effect_buttons = menu.effect_buttons.clone();
            let color_sliders = menu.color_sliders.clone();
            let guard = menu.updating.clone();
            reset_effects.connect_clicked(move |_| {
                let mut next = *picture.borrow();
                next.denoise = 0;
                next.deblur = 0;
                next.thin = 0;
                next.darken = 0;
                next.deband = 0;
                *picture.borrow_mut() = next;
                guard.set(true);
                for (buttons, _) in &effect_buttons {
                    for (index, button) in buttons.iter().enumerate() {
                        if index == 0 {
                            button.add_css_class("active");
                        } else {
                            button.remove_css_class("active");
                        }
                    }
                }
                for (scale, output, key) in &color_sliders {
                    if *key == "brightness" || *key == "contrast" || *key == "saturation" || *key == "gamma" || *key == "hue" {
                        scale.set_value(0.0);
                        output.set_text("0");
                    }
                }
                guard.set(false);
                command(EnhanceCommand::Picture(next));
            });
        }
        for (index, button) in &menu.preset_buttons {
            let command = menu.callbacks.command.clone();
            let picture = menu.picture.clone();
            let sliders = menu.color_sliders.clone();
            let guard = menu.updating.clone();
            let values = preset_defs[*index].1;
            button.connect_clicked(move |_| {
                let mut next = *picture.borrow();
                for (field, value) in COLOR_KEYS.iter().zip(values.iter()) {
                    set_picture_field(&mut next, field, *value);
                }
                *picture.borrow_mut() = next;
                guard.set(true);
                for (scale, output, key) in &sliders {
                    let value = COLOR_KEYS
                        .iter()
                        .zip(values.iter())
                        .find(|(name, _)| *name == key)
                        .map(|(_, v)| *v)
                        .unwrap_or(0);
                    scale.set_value(value as f64);
                    output.set_text(&value.to_string());
                }
                guard.set(false);
                command(EnhanceCommand::Picture(next));
            });
        }
        for (scale, output, key) in &menu.color_sliders {
            let command = menu.callbacks.command.clone();
            let picture = menu.picture.clone();
            let guard = menu.updating.clone();
            let active = menu.slider_active.clone();
            let timer = menu.slider_timer.clone();
            let key = *key;
            let output = output.clone();
            scale.connect_value_changed(move |scale| {
                if guard.get() {
                    return;
                }
                let value = scale.value() as i64;
                output.set_text(&value.to_string());
                let mut next = *picture.borrow();
                set_picture_field(&mut next, key, value);
                *picture.borrow_mut() = next;
                active.set(true);
                if let Some(id) = timer.borrow_mut().take() {
                    id.remove();
                }
                let timer_c = timer.clone();
                let active_c = active.clone();
                let command_c = command.clone();
                let id = glib::timeout_add_local_once(Duration::from_millis(120), move || {
                    command_c(EnhanceCommand::Picture(next));
                    active_c.set(false);
                    *timer_c.borrow_mut() = None;
                });
                *timer.borrow_mut() = Some(id);
            });
        }
        {
            let press = gtk4::GestureClick::new();
            let command = menu.callbacks.command.clone();
            press.connect_pressed(move |_, _, _, _| command(EnhanceCommand::Compare(true)));
            let release_command = menu.callbacks.command.clone();
            press.connect_released(move |_, _, _, _| release_command(EnhanceCommand::Compare(false)));
            menu.compare_btn.add_controller(press);
        }
        menu
    }

    pub fn button(&self) -> &Button {
        &self.button
    }

    pub fn popover(&self) -> &Popover {
        &self.popover
    }

    pub fn update(&self, snapshot: &PlayerSnapshot) {
        if self.updating.get() {
            return;
        }
        *self.picture.borrow_mut() = snapshot.picture;
        self.enhancement.set(snapshot.enhancement);
        self.motion.set(snapshot.motion);
        if self.chosen_enhancement.get().is_some_and(|value| value == snapshot.enhancement) {
            self.chosen_enhancement.set(None);
        }
        if self.chosen_motion.get().is_some_and(|value| value == snapshot.motion) {
            self.chosen_motion.set(None);
        }
        let enhancement = self.chosen_enhancement.get().unwrap_or(snapshot.enhancement);
        let motion = self.chosen_motion.get().unwrap_or(snapshot.motion);
        for (level, button) in &self.quality_buttons {
            if *level == enhancement {
                button.add_css_class("active");
            } else {
                button.remove_css_class("active");
            }
        }
        for (mode, button) in &self.motion_buttons {
            if *mode == motion {
                button.add_css_class("active");
            } else {
                button.remove_css_class("active");
            }
        }
        for (buttons, key) in &self.effect_buttons {
            let value = picture_field(&snapshot.picture, key);
            for (index, button) in buttons.iter().enumerate() {
                if index as i64 == value {
                    button.add_css_class("active");
                } else {
                    button.remove_css_class("active");
                }
            }
        }
        if !self.slider_active.get() {
            self.updating.set(true);
            for (scale, output, key) in &self.color_sliders {
                let value = picture_field(&snapshot.picture, key);
                scale.set_value(value as f64);
                output.set_text(&value.to_string());
            }
            self.updating.set(false);
        }
        // The 24 is the video's own frame rate; the original also shows the monitor's rate,
        // which is what interpolation targets when "سلس" is selected.
        let video_fps = if snapshot.fps > 0.0 {
            format!("{:.1}", snapshot.fps)
        } else {
            "—".into()
        };
        // mpv only reports the monitor rate while display-sync is active; GDK always knows it.
        let gdk_rate = gdk4::Display::default()
            .and_then(|display| {
                let monitors = display.monitors();
                monitors.item(0).and_then(|item| item.downcast::<gdk4::Monitor>().ok())
            })
            .map(|monitor| monitor.refresh_rate() as f64 / 1000.0)
            .unwrap_or(0.0);
        let display = snapshot.display_fps.max(snapshot.display_rate).max(gdk_rate);
        let screen_fps = if display > 0.0 {
            format!("{display:.0}")
        } else {
            "—".into()
        };
        self.fps_label
            .set_text(&crate::gtk_ui::i18n::t_fmt("الفيديو: {}  ·  على الشاشة: {}", &[format!("{}", video_fps), format!("{}", screen_fps)]));
    }
}

fn picture_field(picture: &Picture, key: &str) -> i64 {
    match key {
        "deblur" => picture.deblur,
        "darken" => picture.darken,
        "thin" => picture.thin,
        "denoise" => picture.denoise,
        "deband" => picture.deband,
        "brightness" => picture.brightness,
        "contrast" => picture.contrast,
        "saturation" => picture.saturation,
        "gamma" => picture.gamma,
        "hue" => picture.hue,
        _ => 0,
    }
}

fn set_picture_field(picture: &mut Picture, key: &str, value: i64) {
    match key {
        "deblur" => picture.deblur = value,
        "darken" => picture.darken = value,
        "thin" => picture.thin = value,
        "denoise" => picture.denoise = value,
        "deband" => picture.deband = value,
        "brightness" => picture.brightness = value,
        "contrast" => picture.contrast = value,
        "saturation" => picture.saturation = value,
        "gamma" => picture.gamma = value,
        "hue" => picture.hue = value,
        _ => {}
    }
}
