//! Settings → Plugins: scraper repositories (Nuvio `manifest.json`) — install, refresh, remove,
//! per-scraper switches and the plugin log. The service layer (`nuvio-app::services::plugins`)
//! does all validation and sandboxing; this module only drives the UI.

use crate::gtk_ui::i18n::t;
use crate::gtk_ui::util::run_blocking;
use gtk4::prelude::*;
use gtk4::{Align, Box as GtkBox, Button, Entry, Label, Orientation, Switch, TextView};
use nuvio_app::services::plugins::PluginsView;
use nuvio_app::AppCore;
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
    let row = GtkBox::new(Orientation::Horizontal, 10);
    row.set_direction(crate::gtk_ui::i18n::text_direction());
    row.add_css_class("setting-row");
    let label = Label::new(Some(name));
    label.set_xalign(crate::gtk_ui::i18n::start_align());
    label.set_halign(Align::Fill);
    label.set_hexpand(true);
    row.append(&label);
    row.append(control);
    row
}

fn date_text(millis: i64) -> String {
    if millis <= 0 {
        return "—".into();
    }
    let seconds = millis / 1000;
    // UTC date without pulling in a date crate: civil-from-days algorithm.
    let days = seconds.div_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if month <= 2 { 1 } else { 0 };
    format!("{year:04}-{:02}-{:02}", month, day)
}

pub fn build(core: Arc<AppCore>, body: GtkBox) {
    body.append(&muted(&t("مستودعات سكريبتات Nuvio (manifest.json). تُحمَّل السكريبتات وتُتحقَّق قبل الحفظ، وتعمل في بيئة معزولة بلا وصول إلى شبكة الجهاز."),
    ));

    let enable = Switch::new();
    body.append(&row(&t("تفعيل plugins المصادر"), &enable));

    let address = Entry::new();
    address.set_placeholder_text(Some("https://…/manifest.json"));
    address.set_hexpand(true);
    let add = Button::with_label(&t("إضافة مستودع"));
    add.add_css_class("primary");
    let install_row = GtkBox::new(Orientation::Horizontal, 8);
    install_row.set_direction(crate::gtk_ui::i18n::text_direction());
    install_row.append(&add);
    install_row.append(&address);
    body.append(&install_row);

    let feedback = muted("");
    body.append(&feedback);

    let repos = GtkBox::new(Orientation::Vertical, 10);
    repos.set_direction(crate::gtk_ui::i18n::text_direction());
    body.append(&repos);

    let reload_slot: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let suppress_toggle: Rc<std::cell::Cell<bool>> = Rc::new(std::cell::Cell::new(false));

    body.append(&heading(&t("فهرس السكريبتات")));
    let index_url = Entry::new();
    index_url.set_placeholder_text(Some("https://…/plugin-index.json"));
    index_url.set_text(&core.plugins.index_url(core.active_profile()));
    index_url.set_hexpand(true);
    let index_save = Button::with_label(&t("حفظ رابط الفهرس"));
    index_save.add_css_class("secondary");
    let index_load = Button::with_label(&t("تحميل الفهرس"));
    index_load.add_css_class("secondary");
    let index_status = muted("");
    let index_list = GtkBox::new(Orientation::Vertical, 6);
    index_list.set_direction(crate::gtk_ui::i18n::text_direction());
    let index_row = GtkBox::new(Orientation::Horizontal, 8);
    index_row.set_direction(crate::gtk_ui::i18n::text_direction());
    index_row.append(&index_load);
    index_row.append(&index_save);
    index_row.append(&index_url);
    body.append(&index_row);
    body.append(&index_status);
    body.append(&index_list);
    let core_for_index_load = core.clone();
    {
        let core = core.clone();
        let index_url = index_url.clone();
        let index_status = index_status.clone();
        index_save.connect_clicked(move |_| {
            let url = index_url.text().trim().to_string();
            match core.plugins.set_index_url(core.active_profile(), url) {
                Ok(()) => index_status.set_text(&t("✓ تم حفظ رابط الفهرس.")),
                Err(error) => index_status.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر الحفظ: {}", &[format!("{}", error)])),
            }
        });
    }
    {
        let install_core = core_for_index_load.clone();
        let index_list = index_list.clone();
        let index_status = index_status.clone();
        let index_url = index_url.clone();
        let slot = reload_slot.clone();
        index_load.connect_clicked(move |_| {
            let url = index_url.text().trim().to_string();
            if url.is_empty() {
                index_status.set_text(&t("أدخل رابط الفهرس أولاً."));
                return;
            }
            index_status.set_text(&t("جارٍ تحميل الفهرس…"));
            let install_core_for_done = install_core.clone();
            let core = install_core.clone();
            let index_list = index_list.clone();
            let index_status = index_status.clone();
            let slot = slot.clone();
            run_blocking(
                "nuvio-plugins-index",
                move || {
                    core.runtime
                        .block_on(core.plugins.fetch_index(&url))
                },
                move |result| match result {
                    Ok(entries) => {
                        let install_core_for_entries = install_core_for_done.clone();
                        while let Some(child) = index_list.first_child() {
                            index_list.remove(&child);
                        }
                        index_status.set_text(&crate::gtk_ui::i18n::t_fmt("{} مستودعاً في الفهرس.", &[format!("{}", entries.len())]));
                        for entry in entries {
                            let card = GtkBox::new(Orientation::Horizontal, 8);
                            card.set_direction(crate::gtk_ui::i18n::text_direction());
                            card.add_css_class("episode-row");
                            let label = Label::new(Some(&format!(
                                "{} — {} · {} · {}",
                                entry.name,
                                entry.kind,
                                entry.plugins,
                                entry.languages.join(", ")
                            )));
                            label.set_xalign(crate::gtk_ui::i18n::start_align());
                            label.set_halign(Align::Fill);
                            label.set_hexpand(true);
                            label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                            let install = Button::with_label(&t("تثبيت"));
                            install.add_css_class("secondary");
                            {
                                let core = install_core_for_entries.clone();
                                let slot = slot.clone();
                                let index_status = index_status.clone();
                                let url = entry.url.clone();
                                install.connect_clicked(move |_| {
                                    let core = core.clone();
                                    let slot = slot.clone();
                                    let index_status = index_status.clone();
                                    let url = url.clone();
                                    index_status.set_text(&t("جارٍ التثبيت…"));
                                    run_blocking(
                                        "nuvio-plugins-index-install",
                                        move || {
                                            core.runtime
                                                .block_on(core.plugins.add(core.active_profile(), &url))
                                        },
                                        move |result| {
                                            match result {
                                                Ok(_) => {
                                                    index_status.set_text(&t("✓ تم التثبيت."));
                                                    if let Some(reload) = slot.borrow().as_ref() {
                                                        (reload.as_ref())();
                                                    }
                                                }
                                                Err(error) => index_status.set_text(&crate::gtk_ui::i18n::localize(&error)),
                                            }
                                        },
                                    );
                                });
                            }
                            card.append(&install);
                            card.append(&label);
                            index_list.append(&card);
                        }
                    }
                    Err(error) => index_status.set_text(&crate::gtk_ui::i18n::localize(&error)),
                },
            );
        });
    }

    body.append(&heading(&t("سجل السكريبتات")));
    let log_view = TextView::new();
    log_view.set_monospace(true);
    log_view.set_vexpand(true);
    log_view.set_height_request(crate::gtk_ui::px(180));
    log_view.set_editable(false);
    let log_actions = GtkBox::new(Orientation::Horizontal, 8);
    log_actions.set_direction(crate::gtk_ui::i18n::text_direction());
    let log_refresh = Button::with_label(&t("تحديث السجل"));
    log_refresh.add_css_class("secondary");
    let log_clear = Button::with_label(&t("مسح السجل"));
    log_clear.add_css_class("secondary");
    log_actions.append(&log_clear);
    log_actions.append(&log_refresh);
    body.append(&log_view);
    body.append(&log_actions);

    let reload: Rc<dyn Fn()> = {
        let core = core.clone();
        let enable = enable.clone();
        let repos = repos.clone();
        let feedback = feedback.clone();
        let log_view = log_view.clone();
        let slot = reload_slot.clone();
        let suppress = suppress_toggle.clone();
        Rc::new(move || {
            let core = core.clone();
            let enable = enable.clone();
            let repos = repos.clone();
            let feedback = feedback.clone();
            let log_view = log_view.clone();
            let slot = slot.clone();
            let view: PluginsView = core.plugins.view(core.active_profile());

            suppress.set(true);
            enable.set_active(view.enabled);
            suppress.set(false);
            enable.set_sensitive(!view.scrapers.is_empty());

            while let Some(child) = repos.first_child() {
                repos.remove(&child);
            }
            if let Some(error) = view.error.as_deref().filter(|text| !text.is_empty()) {
                feedback.set_text(&crate::gtk_ui::i18n::localize(error));
            }
            if view.repositories.is_empty() {
                repos.append(&muted(&t("لا مستودعات مضافة.")));
            }
            for repository in view.repositories {
                let card = GtkBox::new(Orientation::Vertical, 8);
                card.set_direction(crate::gtk_ui::i18n::text_direction());
                card.add_css_class("episode-row");

                let title = Label::new(Some(&crate::gtk_ui::i18n::t_fmt("{} · v{} · {} سكريبت · {}", &[format!("{}", repository.name), format!("{}", repository.version), format!("{}", repository.scraper_count), format!("{}", if repository.last_updated > 0 {
                        crate::gtk_ui::i18n::t_fmt("آخر تحديث {}", &[format!("{}", date_text(repository.last_updated))])
                    } else {
                        t("لم يُحدَّث")
                    })])));
                title.set_xalign(crate::gtk_ui::i18n::start_align());
                title.set_halign(Align::Fill);
                title.set_wrap(true);
                card.append(&title);
                if let Some(description) = repository.description.as_deref().filter(|text| !text.is_empty()) {
                    card.append(&muted(description));
                }

                let actions = GtkBox::new(Orientation::Horizontal, 8);
                actions.set_direction(crate::gtk_ui::i18n::text_direction());
                let refresh = Button::with_label(&t("تحديث"));
                refresh.add_css_class("secondary");
                {
                    let core = core.clone();
                    let feedback = feedback.clone();
                    let slot = slot.clone();
                    let key = repository.key.clone();
                    refresh.connect_clicked(move |_| {
                        feedback.set_text(&t("جارٍ تحديث المستودع…"));
                        let core = core.clone();
                        let feedback = feedback.clone();
                        let slot = slot.clone();
                        let key = key.clone();
                        run_blocking(
                            "nuvio-plugins-refresh",
                            move || {
                                core.runtime
                                    .block_on(core.plugins.refresh(core.active_profile(), &key))
                            },
                            move |result| match result {
                                Ok(_) => {
                                    feedback.set_text(&t("✓ تم تحديث المستودع."));
                                    if let Some(reload) = slot.borrow().as_ref() {
                                        (reload.as_ref())();
                                    }
                                }
                                Err(error) => feedback.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر التحديث: {}", &[format!("{}", error)])),
                            },
                        );
                    });
                }
                actions.append(&refresh);

                let remove = Button::with_label(&t("حذف"));
                remove.add_css_class("secondary");
                {
                    let core = core.clone();
                    let feedback = feedback.clone();
                    let slot = slot.clone();
                    let key = repository.key.clone();
                    remove.connect_clicked(move |button| {
                        if button.label().as_deref() != Some(t("تأكيد؟").as_str()) {
                            button.set_label(&t("تأكيد؟"));
                            return;
                        }
                        let core = core.clone();
                        let feedback = feedback.clone();
                        let slot = slot.clone();
                        let key = key.clone();
                        run_blocking(
                            "nuvio-plugins-remove",
                            move || {
                                core.plugins
                                    .remove(core.active_profile(), &key)
                                    .map_err(|error| error.to_string())
                            },
                            move |result| match result {
                                Ok(_) => {
                                    feedback.set_text(&t("تم حذف المستودع."));
                                    if let Some(reload) = slot.borrow().as_ref() {
                                        (reload.as_ref())();
                                    }
                                }
                                Err(error) => feedback.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر الحذف: {}", &[format!("{}", error)])),
                            },
                        );
                    });
                }
                actions.append(&remove);
                card.append(&actions);

                for scraper in view.scrapers.iter().filter(|s| s.repository_key == repository.key) {
                    let toggle = Switch::new();
                    toggle.set_active(scraper.enabled);
                    toggle.set_sensitive(scraper.manifest_enabled);
                    {
                        let core = core.clone();
                        let feedback = feedback.clone();
                        let key = scraper.key.clone();
                        toggle.connect_state_set(move |_, active| {
                            if let Err(error) = core.plugins.set_scraper_enabled(core.active_profile(), &key, active) {
                                feedback.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر الحفظ: {}", &[format!("{}", error)]));
                            }
                            glib::Propagation::Proceed
                        });
                    }
                    let description = format!(
                        "v{} · {}",
                        scraper.version,
                        scraper.supported_types.join(", ")
                    );
                    card.append(&row(&format!("{} — {}", scraper.name, description), &toggle));
                }
                repos.append(&card);
            }

            let logs = core.plugins.logs();
            let mut text = String::new();
            for (id, message) in logs {
                text.push_str(&format!("[{id}]\n{message}\n\n"));
            }
            log_view.buffer().set_text(&(if text.is_empty() {
                t("لا سجل بعد. شغّل مصدراً من plugins لرؤية ما يقوله السكريبت.")
            } else {
                text.clone()
            }));
        })
    };
    *reload_slot.borrow_mut() = Some(reload.clone());

    {
        let core = core.clone();
        let feedback = feedback.clone();
        let slot = reload_slot.clone();
        let suppress = suppress_toggle.clone();
        enable.connect_state_set(move |_, active| {
            if suppress.get() {
                return glib::Propagation::Proceed;
            }
            let core = core.clone();
            let feedback = feedback.clone();
            let slot = slot.clone();
            run_blocking(
                "nuvio-plugins-enable",
                move || {
                    core.plugins
                        .set_enabled(core.active_profile(), active)
                        .map(|_| ())
                        .map_err(|error| error.to_string())
                },
                move |result| {
                    if let Err(error) = result {
                        feedback.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر الحفظ: {}", &[format!("{}", error)]));
                    }
                    if let Some(reload) = slot.borrow().as_ref() {
                        (reload.as_ref())();
                    }
                },
            );
            glib::Propagation::Proceed
        });
    }
    {
        let core = core.clone();
        let address = address.clone();
        let feedback = feedback.clone();
        let slot = reload_slot.clone();
        add.connect_clicked(move |_| {
            let url = address.text().trim().to_string();
            if url.is_empty() {
                feedback.set_text(&t("أدخل رابط المستودع أولاً."));
                return;
            }
            address.set_text("");
            feedback.set_text(&t("جارٍ تنزيل المستودع والتحقق من السكريبتات…"));
            let core = core.clone();
            let feedback = feedback.clone();
            let slot = slot.clone();
            run_blocking(
                "nuvio-plugins-add",
                move || {
                    core.runtime
                        .block_on(core.plugins.add(core.active_profile(), &url))
                },
                move |result| match result {
                    Ok(view) => {
                        let message = view
                            .error
                            .as_deref()
                            .map(crate::gtk_ui::i18n::localize)
                            .unwrap_or_else(|| t("✓ تمت إضافة المستودع."));
                        feedback.set_text(&message);
                        if let Some(reload) = slot.borrow().as_ref() {
                            (reload.as_ref())();
                        }
                    }
                    Err(error) => feedback.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر التثبيت: {}", &[format!("{}", error)])),
                },
            );
        });
    }
    {
        let slot = reload_slot.clone();
        log_refresh.connect_clicked(move |_| {
            if let Some(reload) = slot.borrow().as_ref() {
                (reload.as_ref())();
            }
        });
    }
    {
        let core = core.clone();
        let slot = reload_slot.clone();
        log_clear.connect_clicked(move |_| {
            core.plugins.clear_logs();
            if let Some(reload) = slot.borrow().as_ref() {
                (reload.as_ref())();
            }
        });
    }

    (reload.as_ref())();
}
