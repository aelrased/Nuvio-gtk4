//! Settings → Details: enable/reorder the sections of the details screen and tune its cards,
//! backed by `ProfileSettings.meta_screen` (`MetaScreenSettings` in nuvio-store).

use crate::gtk_ui::i18n::t;
use gtk4::prelude::*;
use gtk4::{Align, Box as GtkBox, Button, DropDown, Label, Orientation, Switch};
use nuvio_app::AppCore;
use nuvio_store::settings::{MetaSectionSetting, MetaScreenSettings};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

fn muted(text: &str) -> Label {
    let label = Label::new(Some(text));
    label.add_css_class("muted");
    label.set_wrap(true);
    label.set_max_width_chars(90);
    label.set_xalign(crate::gtk_ui::i18n::start_align());
    label.set_halign(Align::Fill);
    label
}

fn heading(text: &str) -> Label {
    let label = Label::new(Some(text));
    label.add_css_class("settings-subhead");
    label.set_xalign(crate::gtk_ui::i18n::start_align());
    label.set_halign(Align::Fill);
    label
}

fn row(name: &str, control: &impl IsA<gtk4::Widget>) -> GtkBox {
    let row = GtkBox::new(Orientation::Horizontal, 8);
    row.set_direction(crate::gtk_ui::i18n::text_direction());
    let label = Label::new(Some(name));
    label.set_xalign(crate::gtk_ui::i18n::start_align());
    label.set_halign(Align::Fill);
    label.set_hexpand(true);
    row.append(&label);
    row.append(control);
    row
}

fn section_label(key: &str) -> String {
    match key {
        "actions" => t("أزرار التشغيل والمفضلة والمشاهدة"),
        "overview" => t("نظرة عامة"),
        "episodes" => t("الحلقات والمواسم"),
        "cast" => t("طاقم التمثيل"),
        "details" => t("معلومات إضافية ودليل الوالدين"),
        "production" => t("الإنتاج والشبكات"),
        "trailers" => t("التريلرات"),
        "comments" => t("تعليقات Trakt"),
        "collection" => t("المجموعة"),
        "moreLikeThis" => t("مشابه"),
        other => other.to_string(),
    }
}

pub fn build(core: Arc<AppCore>, body: GtkBox) {
    let profile = core.active_profile();
    let state = Rc::new(RefCell::new(
        core.app_store
            .profile_settings(profile)
            .unwrap_or_default()
            .meta_screen,
    ));
    let status = muted("");

    let commit = {
        let core = core.clone();
        let state = state.clone();
        let status = status.clone();
        Rc::new(move || {
            let next = state.borrow().clone();
            if let Err(error) = core.app_store.update_profile_settings(core.active_profile(), |settings| {
                settings.meta_screen = next.clone();
            }) {
                status.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر الحفظ: {}", &[format!("{}", error)]));
            }
        })
    };

    let backgrounds = ["dominant_color", "cinematic", "normal"];
    let background_names = [t("اللون المسيطر"), t("سينمائي"), t("عادي")];
    let background_refs: Vec<&str> = background_names.iter().map(|s| s.as_str()).collect();
    let background = DropDown::from_strings(&background_refs);
    {
        let state = state.clone();
        let commit = commit.clone();
        let names_ref: Vec<&str> = backgrounds.to_vec();
        background.connect_selected_notify(move |drop| {
            state.borrow_mut().background_mode = names_ref[drop.selected() as usize].to_string();
            commit();
        });
    }
    let current = backgrounds
        .iter()
        .position(|value| *value == state.borrow().background_mode)
        .unwrap_or(0);
    background.set_selected(current as u32);
    body.append(&row(&t("خلفية شاشة التفاصيل"), &background));

    let card_styles = ["horizontal", "list"];
    let card_names = [t("أفقي"), t("قائمة")];
    let card_refs: Vec<&str> = card_names.iter().map(|s| s.as_str()).collect();
    let cards = DropDown::from_strings(&card_refs);
    {
        let state = state.clone();
        let commit = commit.clone();
        let values: Vec<&str> = card_styles.to_vec();
        cards.connect_selected_notify(move |drop| {
            state.borrow_mut().episode_card_style = values[drop.selected() as usize].to_string();
            commit();
        });
    }
    let current = card_styles
        .iter()
        .position(|value| *value == state.borrow().episode_card_style)
        .unwrap_or(0);
    cards.set_selected(current as u32);
    body.append(&row(&t("شكل بطاقة الحلقة"), &cards));

    let visibility = ["SHOW_ALL", "HIDE_WATCHED", "HIDE_ALL"];
    let visibility_names = [t("إظهار الكل"), t("إخفاء المشاهدة"), t("إخفاء الكل")];
    let visibility_refs: Vec<&str> = visibility_names.iter().map(|s| s.as_str()).collect();
    let ratings = DropDown::from_strings(&visibility_refs);
    {
        let state = state.clone();
        let commit = commit.clone();
        let values: Vec<&str> = visibility.to_vec();
        ratings.connect_selected_notify(move |drop| {
            state.borrow_mut().episode_ratings_visibility = values[drop.selected() as usize].to_string();
            commit();
        });
    }
    let current = visibility
        .iter()
        .position(|value| *value == state.borrow().episode_ratings_visibility)
        .unwrap_or(0);
    ratings.set_selected(current as u32);
    body.append(&row(&t("تقييمات الحلقات"), &ratings));

    let switches: [(String, fn(&mut MetaScreenSettings, bool), fn(&MetaScreenSettings) -> bool); 6] = [
        (t("إظهار التقييمات الإجمالية"), |s, v| s.show_overall_ratings = v, |s| s.show_overall_ratings),
        (t("تشغيل التريلر في البطل"), |s, v| s.hero_trailer_playback = v, |s| s.hero_trailer_playback),
        (t("تبويبات للحلقات"), |s, v| s.tab_layout = v, |s| s.tab_layout),
        (t("تعتيق الحلقات غير المشاهدة"), |s, v| s.blur_unwatched_episodes = v, |s| s.blur_unwatched_episodes),
        (t("تعليقات Trakt"), |s, v| s.trakt_comments_enabled = v, |s| s.trakt_comments_enabled),
        (t("انتقال بوستر متحرك"), |s, v| s.poster_transition_enabled = v, |s| s.poster_transition_enabled),
    ];
    for (label, apply, get) in switches {
        let toggle = Switch::new();
        toggle.set_active(get(&state.borrow()));
        {
            let state = state.clone();
            let commit = commit.clone();
            toggle.connect_state_set(move |_, active| {
                apply(&mut state.borrow_mut(), active);
                commit();
                glib::Propagation::Proceed
            });
        }
        body.append(&row(&label, &toggle));
    }

    body.append(&heading(&t("ترتيب أقسام شاشة التفاصيل")));
    body.append(&muted(&t("عطّل قسماً أو حرّكه بالأسهم ليظهر بالترتيب الذي تفضّله عند فتح أي عنوان."),
    ));
    let list = GtkBox::new(Orientation::Vertical, 6);
    list.set_direction(crate::gtk_ui::i18n::text_direction());
    body.append(&list);

    let reload_slot: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let reload: Rc<dyn Fn()> = {
        let state = state.clone();
        let list = list.clone();
        let commit = commit.clone();
        let slot = reload_slot.clone();
        Rc::new(move || {
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            let state = state.clone();
            let list = list.clone();
            let commit = commit.clone();
            let slot = slot.clone();
            let mut sections: Vec<MetaSectionSetting> = state.borrow().sections.clone();
            sections.sort_by_key(|section| section.order);
            for (index, section) in sections.iter().enumerate() {
                let card = GtkBox::new(Orientation::Horizontal, 8);
                card.set_direction(crate::gtk_ui::i18n::text_direction());
                card.add_css_class("episode-row");
                let label = Label::new(Some(&section_label(&section.key)));
                label.set_xalign(crate::gtk_ui::i18n::start_align());
                label.set_halign(Align::Fill);
                label.set_hexpand(true);
                label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                card.append(&label);

                let up = Button::with_label("↑");
                up.add_css_class("secondary");

                let down = Button::with_label("↓");
                down.add_css_class("secondary");
                {
                    let state = state.clone();
                    let commit = commit.clone();
                    let slot = slot.clone();
                    let index = index;
                    up.connect_clicked(move |_| {
                        if index == 0 {
                            return;
                        }
                        let mut sections = state.borrow().sections.clone();
                        sections.sort_by_key(|section| section.order);
                        sections.swap(index - 1, index);
                        let mut order = 0;
                        for section in &mut sections {
                            section.order = order;
                            order += 1;
                        }
                        state.borrow_mut().sections = sections;
                        commit();
                        if let Some(reload) = slot.borrow().as_ref() {
                            (reload.as_ref())();
                        }
                    });
                }
                {
                    let state = state.clone();
                    let commit = commit.clone();
                    let slot = slot.clone();
                    let index = index;
                    let last = sections.len() - 1;
                    down.connect_clicked(move |_| {
                        if index >= last {
                            return;
                        }
                        let mut sections = state.borrow().sections.clone();
                        sections.sort_by_key(|section| section.order);
                        sections.swap(index, index + 1);
                        let mut order = 0;
                        for section in &mut sections {
                            section.order = order;
                            order += 1;
                        }
                        state.borrow_mut().sections = sections;
                        commit();
                        if let Some(reload) = slot.borrow().as_ref() {
                            (reload.as_ref())();
                        }
                    });
                }
                let toggle = Switch::new();
                toggle.set_active(section.enabled);
                {
                    let state = state.clone();
                    let commit = commit.clone();
                    let key = section.key.clone();
                    toggle.connect_state_set(move |_, active| {
                        if let Some(item) = state.borrow_mut().sections.iter_mut().find(|item| item.key == key) {
                            item.enabled = active;
                        }
                        commit();
                        glib::Propagation::Proceed
                    });
                }
                card.append(&down);
                card.append(&up);
                card.append(&toggle);
                list.append(&card);
            }
        })
    };
    *reload_slot.borrow_mut() = Some(reload.clone());
    (reload.as_ref())();
    body.append(&status);
}
