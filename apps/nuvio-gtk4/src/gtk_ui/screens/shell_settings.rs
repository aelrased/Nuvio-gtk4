//! Settings → Language and Catalog: UI language and poster/card details of the active profile.

use crate::gtk_ui::i18n::t;
use gtk4::prelude::*;
use gtk4::{Align, Box as GtkBox, Button, DropDown, Entry, Label, Orientation, Switch};
use nuvio_app::AppCore;
use nuvio_store::settings::{CARD_RADII, CARD_WIDTHS, CUSTOM_POSTER_SCREENS};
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

pub fn build_language(core: Arc<AppCore>, body: GtkBox) {
    let settings = core
        .app_store
        .profile_settings(core.active_profile())
        .unwrap_or_default();
    let status = muted("");
    let names: Vec<&str> = crate::gtk_ui::i18n::LANGUAGE_CHOICES
        .iter()
        .map(|(_, name)| *name)
        .collect();
    let values: Vec<&str> = crate::gtk_ui::i18n::LANGUAGE_CHOICES
        .iter()
        .map(|(code, _)| *code)
        .collect();
    let choice = DropDown::from_strings(&names);
    let current_code = crate::gtk_ui::i18n::normalize_code(
        settings.player.app_language.as_deref().unwrap_or("ar"),
    );
    let current = values
        .iter()
        .position(|value| *value == current_code)
        .unwrap_or(0);
    choice.set_selected(current as u32);
    {
        let core = core.clone();
        let status = status.clone();
        let values = values.to_vec();
        choice.connect_selected_notify(move |drop| {
            let language = values[drop.selected() as usize].to_string();
            let saved_language = language.clone();
            match core.app_store.update_profile_settings(core.active_profile(), |settings| {
                settings.player.app_language = Some(saved_language);
            }) {
                Ok(_) => {
                    crate::gtk_ui::i18n::set_language(&language);
                    status.set_text(&t("✓ تم الحفظ. أعد فتح الصفحات لتطبيق التسميات."));
                }
                Err(error) => status.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر الحفظ: {}", &[format!("{}", error)])),
            }
        });
    }
    body.append(&row(&t("لغة الواجهة"), &choice));
    body.append(&muted(&t(
        "تُترجَم الواجهة بالكامل تقريباً إلى لغات الويب التسع والعشرين؛ ما لم يُترجم يظهر بالإنجليزية.",
    )));
    body.append(&status);
}

pub fn build_catalog(core: Arc<AppCore>, body: GtkBox) {
    let settings = core
        .app_store
        .profile_settings(core.active_profile())
        .unwrap_or_default();
    let cards = settings.player.cards.clone();
    let status = muted("");

    let pattern = Entry::new();
    pattern.set_placeholder_text(Some("https://images.example/{imdb_id}.jpg"));
    pattern.set_text(&cards.custom_poster_url_pattern);
    pattern.set_hexpand(true);
    let save_pattern = Button::with_label(&t("حفظ النمط"));
    save_pattern.add_css_class("secondary");
    {
        let core = core.clone();
        let pattern = pattern.clone();
        let status = status.clone();
        save_pattern.connect_clicked(move |_| {
            let value = pattern.text().trim().to_string();
            match core.app_store.update_profile_settings(core.active_profile(), |settings| {
                settings.player.cards.custom_poster_url_pattern = value;
            }) {
                Ok(_) => status.set_text(&t("✓ تم حفظ نمط الملصقات.")),
                Err(error) => status.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر الحفظ: {}", &[format!("{}", error)])),
            }
        });
    }
    let pattern_row = GtkBox::new(Orientation::Horizontal, 8);
    pattern_row.set_direction(crate::gtk_ui::i18n::text_direction());
    pattern_row.append(&save_pattern);
    pattern_row.append(&pattern);
    body.append(&pattern_row);
    body.append(&muted(&t(
        "الرموز المتاحة: {imdb_id}، {id}، {type}. اتركه فارغاً لاستخدام ملصقات الإضافات.",
    )));

    for screen in CUSTOM_POSTER_SCREENS {
        let toggle = Switch::new();
        toggle.set_active(cards.custom_poster_screens.iter().any(|s| s == screen));
        {
            let core = core.clone();
            let status = status.clone();
            let screen = (*screen).to_string();
            toggle.connect_state_set(move |_, active| {
                if let Err(error) = core.app_store.update_profile_settings(core.active_profile(), |settings| {
                    let list = &mut settings.player.cards.custom_poster_screens;
                    list.retain(|value| value != &screen);
                    if active {
                        list.push(screen.clone());
                    }
                }) {
                    status.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر الحفظ: {}", &[format!("{}", error)]));
                }
                glib::Propagation::Proceed
            });
        }
        body.append(&row(&crate::gtk_ui::i18n::t_fmt("تطبيق النمط في: {}", &[format!("{}", screen)]), &toggle));
    }

    let widths: Vec<String> = CARD_WIDTHS.iter().map(|value| value.to_string()).collect();
    let width_refs: Vec<&str> = widths.iter().map(String::as_str).collect();
    let width = DropDown::from_strings(&width_refs);
    width.set_selected(
        CARD_WIDTHS
            .iter()
            .position(|value| *value == cards.width)
            .unwrap_or(3) as u32,
    );
    {
        let core = core.clone();
        let widths = CARD_WIDTHS.to_vec();
        width.connect_selected_notify(move |drop| {
            let _ = core.app_store.update_profile_settings(core.active_profile(), |settings| {
                settings.player.cards.width = widths[drop.selected() as usize];
            });
        });
    }
    body.append(&row(&t("عرض البطاقة"), &width));

    let radii: Vec<String> = CARD_RADII.iter().map(|value| value.to_string()).collect();
    let radius_refs: Vec<&str> = radii.iter().map(String::as_str).collect();
    let radius = DropDown::from_strings(&radius_refs);
    radius.set_selected(
        CARD_RADII
            .iter()
            .position(|value| *value == cards.radius)
            .unwrap_or(3) as u32,
    );
    {
        let core = core.clone();
        let radii = CARD_RADII.to_vec();
        radius.connect_selected_notify(move |drop| {
            let _ = core.app_store.update_profile_settings(core.active_profile(), |settings| {
                settings.player.cards.radius = radii[drop.selected() as usize];
            });
        });
    }
    body.append(&row(&t("استدارة الزوايا"), &radius));

    let landscape = Switch::new();
    landscape.set_active(cards.landscape);
    {
        let core = core.clone();
        landscape.connect_state_set(move |_, active| {
            let _ = core.app_store.update_profile_settings(core.active_profile(), |settings| {
                settings.player.cards.landscape = active;
            });
            glib::Propagation::Proceed
        });
    }
    body.append(&row(&t("بطاقات أفقية"), &landscape));

    let hide_labels = Switch::new();
    hide_labels.set_active(cards.hide_labels);
    {
        let core = core.clone();
        hide_labels.connect_state_set(move |_, active| {
            let _ = core.app_store.update_profile_settings(core.active_profile(), |settings| {
                settings.player.cards.hide_labels = active;
            });
            glib::Propagation::Proceed
        });
    }
    body.append(&row(&t("إخفاء عناوين البطاقات"), &hide_labels));
    body.append(&status);
}
