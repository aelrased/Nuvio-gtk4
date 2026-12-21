//! Settings → Usenet: NNTP providers, Newznab indexers and a test search. Data stays on this
//! device via `nuvio-app::services::usenet`; secrets are masked in the UI and never logged.

use crate::gtk_ui::i18n::t;
use crate::gtk_ui::util::run_blocking;
use gtk4::prelude::*;
use gtk4::{Align, Box as GtkBox, Button, DropDown, Entry, Label, Orientation, Switch};
use nuvio_app::AppCore;
use nuvio_app::services::easynews;
use nuvio_app::services::title_names;
use nuvio_app::services::usenet::{self, Indexer, Provider, Settings};
use std::cell::{Cell, RefCell};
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

fn field(name: &str, placeholder: &str, secret: bool) -> Entry {
    let entry = Entry::new();
    entry.set_placeholder_text(Some(placeholder));
    if secret {
        entry.set_visibility(false);
    }
    entry.set_hexpand(true);
    let _ = name;
    entry
}

fn row(name: &str, control: &impl IsA<gtk4::Widget>) -> GtkBox {
    let row = GtkBox::new(Orientation::Horizontal, 8);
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

fn save(core: &Arc<AppCore>, settings: &Settings) -> Result<(), String> {
    usenet::set_settings(&core.app_store, core.active_profile(), settings.clone())
}

#[derive(Clone)]
struct ProviderForm {
    name: Entry,
    host: Entry,
    port: Entry,
    user: Entry,
    pass: Entry,
    connections: Entry,
    priority: Entry,
    tls: Switch,
    enabled: Switch,
    edit: Rc<Cell<Option<String>>>,
    save: Button,
}

#[derive(Clone)]
struct IndexerForm {
    name: Entry,
    url: Entry,
    path: Entry,
    key: Entry,
    limit: Entry,
    priority: Entry,
    enabled: Switch,
    edit: Rc<Cell<Option<String>>>,
    save: Button,
}

pub fn build(core: Arc<AppCore>, body: GtkBox, on_play: Rc<dyn Fn(String, String)>) {
    body.append(&muted(&t("مزوّدو NNTP وindexers Newznab على هذا الجهاز فقط. تُستعمل مفاتيحك للبحث والتشغيل من البث المباشر، ولا تُرسل إلى أي خادم."),
    ));

    let settings = Rc::new(RefCell::new(usenet::settings(
        &core.app_store,
        core.active_profile(),
    )));
    let status = muted("");

    let enable = Switch::new();
    enable.set_active(settings.borrow().enabled);
    {
        let core = core.clone();
        let settings = settings.clone();
        let status = status.clone();
        enable.connect_state_set(move |_, active| {
            let mut config = settings.borrow().clone();
            config.enabled = active;
            match save(&core, &config) {
                Ok(()) => {
                    *settings.borrow_mut() = config;
                    status.set_text(&t("تم الحفظ."));
                }
                Err(error) => status.set_text(&crate::gtk_ui::i18n::t_fmt(
                    "تعذّر الحفظ: {}",
                    &[format!("{}", error)],
                )),
            }
            glib::Propagation::Proceed
        });
    }
    body.append(&row(&t("تفعيل Usenet"), &enable));
    body.append(&status);

    // ---- Easynews direct source (its own search, no Newznab indexer) ----
    body.append(&heading(&t("Easynews — بحث مباشر")));
    body.append(&muted(&t("بيانات حساب Easynews تُستعمل من جهازك للبحث مباشرة في نتائج Easynews؛ تظهر المصادر في نافذة المصادر باسم Easynews عند فتح أي فيلم أو حلقة. لا تحتاج indexer ولا جسرًا."),
    ));
    let saved_easy = easynews::settings(&core.app_store, core.active_profile());
    let e_user = field(&t("المستخدم"), "easynews-username", false);
    e_user.set_text(&saved_easy.username);
    let e_pass = field(&t("كلمة المرور"), "password", true);
    e_pass.set_text(&saved_easy.password);
    let e_min = field(&t("أصغر حجم (MB)"), "100", false);
    e_min.set_text(&saved_easy.min_size_mb.to_string());
    let e_enabled = Switch::new();
    e_enabled.set_active(saved_easy.enabled);
    let e_save = Button::with_label(&t("حفظ Easynews"));
    e_save.add_css_class("primary");
    let e_status = muted("");
    {
        let core = core.clone();
        let (user, pass, min, enabled, status) = (
            e_user.clone(),
            e_pass.clone(),
            e_min.clone(),
            e_enabled.clone(),
            e_status.clone(),
        );
        e_save.connect_clicked(move |_| {
            let next = easynews::Settings {
                enabled: enabled.is_active(),
                username: user.text().trim().to_string(),
                password: pass.text().to_string(),
                min_size_mb: min.text().trim().parse().unwrap_or(100).max(0),
            };
            match easynews::set_settings(&core.app_store, core.active_profile(), next) {
                Ok(()) => {
                    status.set_text(&t("✓ تم الحفظ. افتح المصادر لأي عنوان لترى نتائج Easynews."))
                }
                Err(error) => status.set_text(&crate::gtk_ui::i18n::t_fmt(
                    "تعذّر الحفظ: {}",
                    &[format!("{}", error)],
                )),
            }
        });
    }
    body.append(&row(&t("مفعّل"), &e_enabled));
    body.append(&field_row(&t("المستخدم"), &e_user));
    body.append(&field_row(&t("كلمة المرور"), &e_pass));
    body.append(&field_row(&t("أصغر حجم (MB)"), &e_min));
    body.append(&e_save);
    body.append(&e_status);

    let reload_slot: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));

    // ---- NNTP providers ----
    body.append(&heading(&t("مزوّدو NNTP")));
    let provider_list = GtkBox::new(Orientation::Vertical, 8);
    provider_list.set_direction(crate::gtk_ui::i18n::text_direction());
    body.append(&provider_list);

    let p_name = field(&t("الاسم"), "News Provider", false);
    let p_host = field(&t("المضيف"), "news.example.com", false);
    let p_port = field(&t("المنفذ"), "563", false);
    let p_user = field(&t("المستخدم"), "username", false);
    let p_pass = field(&t("كلمة المرور"), "password", true);
    let p_conn = field(&t("الاتصالات"), "20", false);
    let p_priority = field(&t("الأولوية"), "1", false);
    let p_tls = Switch::new();
    p_tls.set_active(true);
    let p_enabled = Switch::new();
    p_enabled.set_active(true);
    let presets = GtkBox::new(Orientation::Horizontal, 6);
    presets.set_direction(gtk4::TextDirection::Ltr);
    for (label, host) in [
        ("Easynews US", "secure-us.news.easynews.com"),
        ("Easynews EU", "secure-eu.news.easynews.com"),
    ] {
        let button = Button::with_label(label);
        button.add_css_class("chip");
        let (name, host_entry, port, tls, connections) = (
            p_name.clone(),
            p_host.clone(),
            p_port.clone(),
            p_tls.clone(),
            p_conn.clone(),
        );
        button.connect_clicked(move |_| {
            name.set_text("Easynews");
            host_entry.set_text(host);
            port.set_text("563");
            tls.set_active(true);
            if connections.text().trim().parse::<u32>().unwrap_or(0) > 60 {
                connections.set_text("60");
            }
        });
        presets.append(&button);
    }
    body.append(&presets);
    let p_edit: Rc<Cell<Option<String>>> = Rc::new(Cell::new(None));
    let p_save = Button::with_label(&t("إضافة مزوّد"));
    p_save.add_css_class("primary");
    let p_form = GtkBox::new(Orientation::Vertical, 6);
    p_form.set_direction(crate::gtk_ui::i18n::text_direction());
    p_form.append(&field_row(&t("الاسم"), &p_name));
    p_form.append(&field_row(&t("المضيف"), &p_host));
    p_form.append(&field_row(&t("المنفذ"), &p_port));
    p_form.append(&field_row(&t("المستخدم"), &p_user));
    p_form.append(&field_row(&t("كلمة المرور"), &p_pass));
    p_form.append(&field_row(&t("الاتصالات"), &p_conn));
    p_form.append(&field_row(&t("الأولوية"), &p_priority));
    p_form.append(&row("TLS (nntps)", &p_tls));
    p_form.append(&row(&t("مفعّل"), &p_enabled));
    p_form.append(&p_save);
    body.append(&p_form);

    // ---- Newznab indexers ----
    body.append(&heading("indexers Newznab"));
    body.append(&muted(&t("هذا القسم لـ indexers الإضافية التي تتحدث Newznab (مثل NZB Finder وNZBGeek). أما Easynews فله بحث مباشر في القسم أعلاه ولا يُضاف هنا."),
    ));
    let indexer_list = GtkBox::new(Orientation::Vertical, 8);
    indexer_list.set_direction(crate::gtk_ui::i18n::text_direction());
    body.append(&indexer_list);

    let i_name = field(&t("الاسم"), "Indexer", false);
    let i_url = field(&t("الرابط"), "https://indexer.example", false);
    let i_path = field(&t("مسار API"), "/api", false);
    let i_key = field(&t("مفتاح API"), "apikey", true);
    let i_limit = field(&t("حد النتائج"), "100", false);
    let i_priority = field(&t("الأولوية"), "1", false);
    let i_enabled = Switch::new();
    i_enabled.set_active(true);
    // One tap fills the NZB Atlas address; only the user's API key is still needed.
    let atlas_preset = Button::with_label("NZB Atlas");
    atlas_preset.add_css_class("chip");
    {
        let (name, url, path) = (i_name.clone(), i_url.clone(), i_path.clone());
        atlas_preset.connect_clicked(move |_| {
            name.set_text("NZB Atlas");
            url.set_text("https://nzbatlas.com");
            path.set_text("/api");
        });
    }
    let preset_row = GtkBox::new(Orientation::Horizontal, 6);
    preset_row.set_direction(gtk4::TextDirection::Ltr);
    preset_row.append(&atlas_preset);
    let i_edit: Rc<Cell<Option<String>>> = Rc::new(Cell::new(None));
    let i_save = Button::with_label(&t("إضافة indexer"));
    i_save.add_css_class("primary");
    let i_form = GtkBox::new(Orientation::Vertical, 6);
    i_form.set_direction(crate::gtk_ui::i18n::text_direction());
    i_form.append(&preset_row);
    i_form.append(&field_row(&t("الاسم"), &i_name));
    i_form.append(&field_row(&t("الرابط"), &i_url));
    i_form.append(&field_row(&t("مسار API"), &i_path));
    i_form.append(&field_row(&t("مفتاح API"), &i_key));
    i_form.append(&field_row(&t("حد النتائج"), &i_limit));
    i_form.append(&field_row(&t("الأولوية"), &i_priority));
    i_form.append(&row(&t("مفعّل"), &i_enabled));
    i_form.append(&i_save);
    body.append(&i_form);

    let provider_form = ProviderForm {
        name: p_name.clone(),
        host: p_host.clone(),
        port: p_port.clone(),
        user: p_user.clone(),
        pass: p_pass.clone(),
        connections: p_conn.clone(),
        priority: p_priority.clone(),
        tls: p_tls.clone(),
        enabled: p_enabled.clone(),
        edit: p_edit.clone(),
        save: p_save.clone(),
    };
    let indexer_form = IndexerForm {
        name: i_name.clone(),
        url: i_url.clone(),
        path: i_path.clone(),
        key: i_key.clone(),
        limit: i_limit.clone(),
        priority: i_priority.clone(),
        enabled: i_enabled.clone(),
        edit: i_edit.clone(),
        save: i_save.clone(),
    };

    // ---- test search ----
    body.append(&heading(&t("بحث تجريبي")));
    let kind_names = [t("فيلم"), t("مسلسل")];
    let kind_refs: Vec<&str> = kind_names.iter().map(|s| s.as_str()).collect();
    let kind = DropDown::from_strings(&kind_refs);
    let imdb = field("IMDb", "tt15398776", false);
    let query = field(&t("أو عنوان"), "Oppenheimer", false);
    let season = field(&t("الموسم"), "1", false);
    let episode = field(&t("الحلقة"), "1", false);
    let search_button = Button::with_label(&t("بحث في indexers"));
    search_button.add_css_class("primary");
    let results = muted("");
    let results_list = GtkBox::new(Orientation::Vertical, 6);
    results_list.set_direction(crate::gtk_ui::i18n::text_direction());
    let engine_status = muted(
        &(if usenet::engine_available() {
            t("محرّك Usenet: جاهز.")
        } else {
            t("محرّك Usenet: غير موجود — ثبّت nuvio-usenet أو اضبط NUVIO_USENET_ENGINE.")
        }),
    );
    let stop_engine = Button::with_label(&t("إيقاف المحرّك"));
    stop_engine.add_css_class("secondary");
    {
        stop_engine.connect_clicked(move |_| {
            usenet::stop_engine();
        });
    }
    let search_row = GtkBox::new(Orientation::Horizontal, 8);
    search_row.set_direction(crate::gtk_ui::i18n::text_direction());
    search_row.append(&search_button);
    search_row.append(&episode);
    search_row.append(&season);
    body.append(&kind);
    body.append(&imdb);
    body.append(&query);
    body.append(&search_row);
    body.append(&results);
    body.append(&results_list);
    body.append(&engine_status);
    body.append(&stop_engine);

    let reload: Rc<dyn Fn()> = {
        let core = core.clone();
        let settings = settings.clone();
        let provider_list = provider_list.clone();
        let indexer_list = indexer_list.clone();
        let enable = enable.clone();
        let status = status.clone();
        let slot = reload_slot.clone();
        let provider_form = provider_form.clone();
        let indexer_form = indexer_form.clone();
        Rc::new(move || {
            let core = core.clone();
            let settings = settings.clone();
            let provider_list = provider_list.clone();
            let indexer_list = indexer_list.clone();
            let enable = enable.clone();
            let status = status.clone();
            let slot = slot.clone();
            let provider_form = provider_form.clone();
            let indexer_form = indexer_form.clone();
            let config = settings.borrow().clone();
            enable.set_active(config.enabled);

            while let Some(child) = provider_list.first_child() {
                provider_list.remove(&child);
            }
            if config.providers.is_empty() {
                provider_list.append(&muted(&t("لا مزوّدين بعد.")));
            }
            for provider in &config.providers {
                let card = GtkBox::new(Orientation::Horizontal, 8);
                card.set_direction(crate::gtk_ui::i18n::text_direction());
                card.add_css_class("episode-row");
                let label = Label::new(Some(&crate::gtk_ui::i18n::t_fmt(
                    "{} — {}://{}:{}/{} · أولوية {} · {}",
                    &[
                        format!("{}", provider.name),
                        format!("{}", if provider.tls { "nntps" } else { "nntp" }),
                        format!("{}", provider.host),
                        format!("{}", provider.port),
                        format!("{}", provider.connections),
                        format!("{}", provider.priority),
                        format!(
                            "{}",
                            if provider.enabled {
                                t("مفعّل")
                            } else {
                                t("معطّل")
                            }
                        ),
                    ],
                )));
                label.set_xalign(crate::gtk_ui::i18n::start_align());
                label.set_halign(Align::Fill);
                label.set_hexpand(true);
                label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                card.append(&label);

                let edit = Button::with_label(&t("تعديل"));
                edit.add_css_class("secondary");
                let delete = Button::with_label(&t("حذف"));
                delete.add_css_class("secondary");
                let core = core.clone();
                let settings = settings.clone();
                let status = status.clone();
                let slot = slot.clone();
                let form = provider_form.clone();
                {
                    let settings = settings.clone();
                    let status = status.clone();
                    let slot = slot.clone();
                    let core = core.clone();
                    let id = provider.id.clone();
                    delete.connect_clicked(move |button| {
                        if button.label().as_deref() != Some(t("تأكيد؟").as_str()) {
                            button.set_label(&t("تأكيد؟"));
                            return;
                        }
                        let mut config = settings.borrow().clone();
                        config.providers.retain(|item| item.id != id);
                        match save(&core, &config) {
                            Ok(()) => {
                                *settings.borrow_mut() = config;
                                if let Some(reload) = slot.borrow().as_ref() {
                                    (reload.as_ref())();
                                }
                            }
                            Err(error) => status.set_text(&crate::gtk_ui::i18n::t_fmt(
                                "تعذّر الحذف: {}",
                                &[format!("{}", error)],
                            )),
                        }
                    });
                }
                {
                    let id = provider.id.clone();
                    let settings = settings.clone();
                    let form = form.clone();
                    edit.connect_clicked(move |_| {
                        let config = settings.borrow().clone();
                        let Some(item) = config.providers.iter().find(|item| item.id == id) else {
                            return;
                        };
                        form.name.set_text(&item.name);
                        form.host.set_text(&item.host);
                        form.port.set_text(&item.port.to_string());
                        form.user.set_text(&item.username);
                        form.pass.set_text(&item.password);
                        form.connections.set_text(&item.connections.to_string());
                        form.priority.set_text(&item.priority.to_string());
                        form.tls.set_active(item.tls);
                        form.enabled.set_active(item.enabled);
                        form.edit.set(Some(id.clone()));
                        form.save.set_label(&t("حفظ المزوّد"));
                    });
                }
                card.append(&delete);
                card.append(&edit);
                provider_list.append(&card);
            }

            while let Some(child) = indexer_list.first_child() {
                indexer_list.remove(&child);
            }
            if config.indexers.is_empty() {
                indexer_list.append(&muted(&t("لا indexers بعد.")));
            }
            for indexer in &config.indexers {
                let card = GtkBox::new(Orientation::Horizontal, 8);
                card.set_direction(crate::gtk_ui::i18n::text_direction());
                card.add_css_class("episode-row");
                let label = Label::new(Some(&crate::gtk_ui::i18n::t_fmt(
                    "{} — {} · أولوية {} · {}",
                    &[
                        format!("{}", indexer.name),
                        format!("{}", indexer.endpoint()),
                        format!("{}", indexer.priority),
                        format!(
                            "{}",
                            if indexer.enabled {
                                t("مفعّل")
                            } else {
                                t("معطّل")
                            }
                        ),
                    ],
                )));
                label.set_xalign(crate::gtk_ui::i18n::start_align());
                label.set_halign(Align::Fill);
                label.set_hexpand(true);
                label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                card.append(&label);

                let edit = Button::with_label(&t("تعديل"));
                edit.add_css_class("secondary");
                let delete = Button::with_label(&t("حذف"));
                delete.add_css_class("secondary");
                let core = core.clone();
                let settings = settings.clone();
                let status = status.clone();
                let slot = slot.clone();
                let form = indexer_form.clone();
                {
                    let settings = settings.clone();
                    let status = status.clone();
                    let slot = slot.clone();
                    let core = core.clone();
                    let id = indexer.id.clone();
                    delete.connect_clicked(move |button| {
                        if button.label().as_deref() != Some(t("تأكيد؟").as_str()) {
                            button.set_label(&t("تأكيد؟"));
                            return;
                        }
                        let mut config = settings.borrow().clone();
                        config.indexers.retain(|item| item.id != id);
                        match save(&core, &config) {
                            Ok(()) => {
                                *settings.borrow_mut() = config;
                                if let Some(reload) = slot.borrow().as_ref() {
                                    (reload.as_ref())();
                                }
                            }
                            Err(error) => status.set_text(&crate::gtk_ui::i18n::t_fmt(
                                "تعذّر الحذف: {}",
                                &[format!("{}", error)],
                            )),
                        }
                    });
                }
                {
                    let id = indexer.id.clone();
                    let settings = settings.clone();
                    let form = form.clone();
                    edit.connect_clicked(move |_| {
                        let config = settings.borrow().clone();
                        let Some(item) = config.indexers.iter().find(|item| item.id == id) else {
                            return;
                        };
                        form.name.set_text(&item.name);
                        form.url.set_text(&item.api_url);
                        form.path.set_text(&item.api_path);
                        form.key.set_text(&item.api_key);
                        form.limit
                            .set_text(&item.fetch_limit.unwrap_or(100).to_string());
                        form.priority.set_text(&item.priority.to_string());
                        form.enabled.set_active(item.enabled);
                        form.edit.set(Some(id.clone()));
                        form.save.set_label(&t("حفظ الـ indexer"));
                    });
                }
                card.append(&delete);
                card.append(&edit);
                indexer_list.append(&card);
            }
        })
    };
    *reload_slot.borrow_mut() = Some(reload.clone());
    (reload.as_ref())();

    // Save provider form.
    {
        let core = core.clone();
        let settings = settings.clone();
        let status = status.clone();
        let slot = reload_slot.clone();
        let p_edit = p_edit.clone();
        let save_button = p_save.clone();
        p_save.connect_clicked(move |_| {
            let id = p_edit
                .take()
                .unwrap_or_else(|| format!("nntp_{}", now_suffix()));
            let provider = Provider {
                id: id.clone(),
                name: p_name.text().trim().to_string(),
                host: p_host.text().trim().to_string(),
                port: p_port.text().trim().parse().unwrap_or(563),
                tls: p_tls.is_active(),
                username: p_user.text().trim().to_string(),
                password: p_pass.text().to_string(),
                connections: p_conn.text().trim().parse().unwrap_or(20),
                enabled: p_enabled.is_active(),
                priority: p_priority.text().trim().parse().unwrap_or(1),
            };
            if let Some(error) = provider.problem() {
                status.set_text(&crate::gtk_ui::i18n::t_fmt(
                    "بيانات المزوّد غير صالحة: {}",
                    &[format!("{}", error)],
                ));
                return;
            }
            let mut config = settings.borrow().clone();
            if let Some(slot) = config.providers.iter_mut().find(|item| item.id == id) {
                *slot = provider;
            } else {
                config.providers.push(provider);
            }
            match save(&core, &config) {
                Ok(()) => {
                    *settings.borrow_mut() = config;
                    status.set_text(&t("✓ تم حفظ المزوّد."));
                    save_button.set_label(&t("إضافة مزوّد"));
                    if let Some(reload) = slot.borrow().as_ref() {
                        (reload.as_ref())();
                    }
                }
                Err(error) => status.set_text(&crate::gtk_ui::i18n::t_fmt(
                    "تعذّر الحفظ: {}",
                    &[format!("{}", error)],
                )),
            }
        });
    }
    // Save indexer form.
    {
        let core = core.clone();
        let settings = settings.clone();
        let status = status.clone();
        let slot = reload_slot.clone();
        let i_edit = i_edit.clone();
        let save_button = i_save.clone();
        i_save.connect_clicked(move |_| {
            let id = i_edit
                .take()
                .unwrap_or_else(|| format!("idx_{}", now_suffix()));
            let indexer = Indexer {
                id: id.clone(),
                name: i_name.text().trim().to_string(),
                api_url: i_url.text().trim().to_string(),
                api_path: if i_path.text().trim().is_empty() {
                    String::new()
                } else {
                    i_path.text().trim().to_string()
                },
                api_key: i_key.text().trim().to_string(),
                enabled: i_enabled.is_active(),
                priority: i_priority.text().trim().parse().unwrap_or(1),
                fetch_limit: i_limit.text().trim().parse().ok(),
            };
            if indexer.name.is_empty()
                || indexer.endpoint().is_empty()
                || indexer.api_key.is_empty()
            {
                status.set_text(&t("الاسم والرابط ومفتاح API مطلوبة."));
                return;
            }
            let mut config = settings.borrow().clone();
            if let Some(slot) = config.indexers.iter_mut().find(|item| item.id == id) {
                *slot = indexer;
            } else {
                config.indexers.push(indexer);
            }
            match save(&core, &config) {
                Ok(()) => {
                    *settings.borrow_mut() = config;
                    status.set_text(&t("✓ تم حفظ الـ indexer."));
                    save_button.set_label(&t("إضافة indexer"));
                    if let Some(reload) = slot.borrow().as_ref() {
                        (reload.as_ref())();
                    }
                }
                Err(error) => status.set_text(&crate::gtk_ui::i18n::t_fmt(
                    "تعذّر الحفظ: {}",
                    &[format!("{}", error)],
                )),
            }
        });
    }
    // Test search.
    {
        let core = core.clone();
        let settings = settings.clone();
        let results = results.clone();
        let status = status.clone();
        search_button.connect_clicked(move |_| {
            let config = settings.borrow().clone();
            let kind_name = if kind.selected() == 1 { "tv" } else { "movie" };
            let imdb_id = imdb.text().trim().to_string();
            let query_text = query.text().trim().to_string();
            let text_queries = title_names::variants(&query_text);
            let season_num = season.text().trim().parse().ok();
            let episode_num = episode.text().trim().parse().ok();
            results.set_text(&t("جارٍ البحث…"));
            let client = core.client.clone();
            let work_core = core.clone();
            let done_results = results.clone();
            let done_status = status.clone();
            let done_list = results_list.clone();
            let done_core = core.clone();
            let done_config = config.clone();
            let done_play = on_play.clone();
            run_blocking(
                "nuvio-usenet-search",
                move || {
                    work_core.runtime.block_on(usenet::search(
                        &client,
                        &config,
                        kind_name,
                        (!imdb_id.is_empty()).then_some(imdb_id.as_str()),
                        None,
                        season_num,
                        episode_num,
                        &text_queries,
                    ))
                },
                move |result| match result {
                    Ok(releases) => {
                        while let Some(child) = done_list.first_child() {
                            done_list.remove(&child);
                        }
                        done_results.set_text(&crate::gtk_ui::i18n::t_fmt(
                            "{} نتيجة:",
                            &[format!("{}", releases.len())],
                        ));
                        for release in releases.into_iter().take(30) {
                            let row = GtkBox::new(Orientation::Horizontal, 8);
                            row.set_direction(crate::gtk_ui::i18n::text_direction());
                            row.add_css_class("episode-row");
                            let title = Label::new(Some(&format!(
                                "{} — {}{}",
                                release.indexer_name,
                                release.title,
                                release.season.map(|s| format!(" S{s}")).unwrap_or_default()
                            )));
                            title.set_xalign(crate::gtk_ui::i18n::start_align());
                            title.set_halign(Align::Fill);
                            title.set_hexpand(true);
                            title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                            let play = Button::with_label(&t("تشغيل"));
                            play.add_css_class("secondary");
                            {
                                let core = done_core.clone();
                                let config = done_config.clone();
                                let play_callback = done_play.clone();
                                let status = done_status.clone();
                                let name = release.title.clone();
                                play.connect_clicked(move |_| {
                                    let core = core.clone();
                                    let config = config.clone();
                                    let play_callback = play_callback.clone();
                                    let status = status.clone();
                                    let release = release.clone();
                                    let name = name.clone();
                                    status.set_text(&t("جارٍ فتح NZB في المحرّك…"));
                                    let work_core = core.clone();
                                    run_blocking(
                                        "nuvio-usenet-open",
                                        move || {
                                            work_core
                                                .runtime
                                                .block_on(usenet::open_release(&release, &config))
                                        },
                                        move |result| match result {
                                            Ok(url) => {
                                                status.set_text(&t("✓ جاهز للتشغيل."));
                                                (play_callback)(url, name);
                                            }
                                            Err(error) => status.set_text(&crate::gtk_ui::i18n::localize(&error)),
                                        },
                                    );
                                });
                            }
                            row.append(&play);
                            row.append(&title);
                            done_list.append(&row);
                        }
                    }
                    Err(error) => {
                        done_status.set_text(&crate::gtk_ui::i18n::t_fmt(
                            "تعذّر البحث: {}",
                            &[format!("{}", error)],
                        ));
                        done_results.set_text("");
                    }
                },
            );
        });
    }
}

fn field_row(name: &str, control: &impl IsA<gtk4::Widget>) -> GtkBox {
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

fn now_suffix() -> String {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    format!("{millis:x}")
}
