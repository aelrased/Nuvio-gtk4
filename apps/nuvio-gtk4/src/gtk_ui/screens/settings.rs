//! Settings: profile data, addons, playback, plugins, services and about (the shell of the web settings).

use crate::gtk_ui::avatar::AvatarView;
use crate::gtk_ui::i18n::t;
use crate::gtk_ui::i18n::tr;
use crate::gtk_ui::image_loader;
use crate::gtk_ui::screens::{
    collections_editor, details_settings, parental_settings, plugins_manager, services_settings,
    shell_settings, usenet_settings,
};
use crate::gtk_ui::util::run_blocking;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, ContentFit, DropDown, Entry, FlowBox, FlowBoxChild, Label,
    Orientation, PolicyType, ScrolledWindow, Stack, Switch,
};
use nuvio_app::AppCore;
use nuvio_app::services::network::{self, DnsConfig};
use nuvio_store::settings::ProfileSettings;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const SECTION_IDS: &[&str] = &[
    "account",
    "parental",
    "collections",
    "details",
    "catalog",
    "continuewatching",
    "streams",
    "language",
    "fonts",
    "playback",
    "addons",
    "plugins",
    "servers",
    "services",
    "debrid",
    "usenet",
    "network",
    "updates",
    "about",
    "licenses",
];

/// The original app's settings menu: five categories, one group open at a time.
const GROUPS: &[(&str, &[&str])] = &[
    ("you", &["account", "parental"]),
    (
        "look",
        &[
            "collections",
            "details",
            "catalog",
            "continuewatching",
            "streams",
            "language",
            "fonts",
        ],
    ),
    ("media", &["playback", "addons", "plugins", "servers"]),
    ("services", &["services", "debrid", "usenet"]),
    ("system", &["network", "updates", "about", "licenses"]),
];

pub struct SettingsScreen {
    pub root: GtkBox,
    core: Arc<AppCore>,
    content: Stack,
    nav: GtkBox,
    nav_list: GtkBox,
    nav_search: Entry,
    nav_buttons: RefCell<Vec<(String, Button)>>,
    open_group: RefCell<Option<String>>,
    built: Cell<bool>,
    pages: RefCell<Vec<(String, GtkBox)>>,
    /// Profile chip in the side nav; its identity follows the active profile.
    profile_badge: RefCell<Option<(Rc<AvatarView>, Label)>>,
    on_usenet_play: Rc<dyn Fn(String, String)>,
    on_browse_server: Rc<dyn Fn(String, String)>,
    lang: &'static str,
}

impl SettingsScreen {
    pub fn new(
        core: Arc<AppCore>,
        on_usenet_play: Rc<dyn Fn(String, String)>,
        on_browse_server: Rc<dyn Fn(String, String)>,
        lang: &'static str,
    ) -> Rc<Self> {
        let root = GtkBox::new(Orientation::Horizontal, 0);
        root.set_direction(crate::gtk_ui::i18n::text_direction());

        let nav = GtkBox::new(Orientation::Vertical, 4);
        nav.add_css_class("settings-nav");
        nav.set_size_request(crate::gtk_ui::px(220), -1);
        nav.set_margin_top(20);
        nav.set_margin_bottom(20);
        nav.set_margin_start(16);
        nav.set_margin_end(8);
        nav.set_margin_bottom(24);

        // Profile chip, settings search and the grouped menu (web `.settings-nav`).
        let mut profile_badge = None;
        if let Some(profile) = core
            .app_store
            .profiles()
            .ok()
            .and_then(|all| all.get(all.active).cloned())
        {
            let profile_box = GtkBox::new(Orientation::Horizontal, 10);
            profile_box.set_direction(crate::gtk_ui::i18n::text_direction());
            profile_box.set_margin_top(4);
            profile_box.set_margin_bottom(8);
            profile_box.set_margin_start(8);
            profile_box.set_margin_end(8);
            let avatar = Rc::new(AvatarView::new(40, "avatar-initial"));
            avatar.set_profile(&profile);
            let text = GtkBox::new(Orientation::Vertical, 0);
            text.set_direction(crate::gtk_ui::i18n::text_direction());
            text.set_hexpand(true);
            let name = Label::new(Some(&profile.name));
            name.add_css_class("row-title");
            name.set_xalign(crate::gtk_ui::i18n::start_align());
            let subtitle = Label::new(Some(&t("إعدادات هذا الملف الشخصي")));
            subtitle.add_css_class("muted");
            subtitle.add_css_class("small");
            subtitle.set_xalign(crate::gtk_ui::i18n::start_align());
            text.append(&name);
            text.append(&subtitle);
            profile_box.append(&text);
            profile_box.append(&avatar.root);
            nav.append(&profile_box);
            profile_badge = Some((avatar, name));
        }
        let nav_search = Entry::new();
        nav_search.set_placeholder_text(Some(&t("ابحث في الإعدادات")));
        nav_search.set_margin_bottom(8);
        nav_search.set_margin_start(8);
        nav_search.set_margin_end(8);
        nav.append(&nav_search);
        let nav_list = GtkBox::new(Orientation::Vertical, 4);
        nav_list.set_direction(crate::gtk_ui::i18n::text_direction());
        nav.append(&nav_list);

        let nav_scroll = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .width_request(crate::gtk_ui::px(236))
            .vexpand(true)
            .child(&nav)
            .build();
        nav_scroll.set_direction(crate::gtk_ui::i18n::text_direction());
        root.append(&nav_scroll);

        let content = Stack::new();
        content.set_transition_type(gtk4::StackTransitionType::Crossfade);
        content.set_transition_duration(140);
        content.set_hexpand(true);
        content.set_vexpand(true);
        content.set_margin_top(20);
        content.set_margin_bottom(20);
        content.set_margin_start(8);
        content.set_margin_end(16);
        root.append(&content);

        let screen = Rc::new(Self {
            root,
            core,
            content,
            nav,
            nav_list,
            nav_search: nav_search.clone(),
            nav_buttons: RefCell::new(Vec::new()),
            open_group: RefCell::new(Some("you".into())),
            built: Cell::new(false),
            pages: RefCell::new(Vec::new()),
            profile_badge: RefCell::new(profile_badge),
            on_usenet_play,
            on_browse_server,
            lang,
        });
        {
            let screen = screen.clone();
            nav_search.connect_changed(move |_| screen.build_nav_list());
        }
        screen
    }

    /// Builds the settings pages the first time the tab is opened (keeps startup light).
    pub fn ensure_open(self: &Rc<Self>) {
        if self.built.replace(true) {
            return;
        }
        self.build();
        self.show("account");
    }

    /// Profile changed: the pages show per-profile data, so build them again on the next visit.
    pub fn invalidate(&self) {
        if let Some((avatar, name)) = self.profile_badge.borrow().as_ref() {
            if let Some(profile) = self
                .core
                .app_store
                .profiles()
                .ok()
                .and_then(|all| all.get(all.active).cloned())
            {
                avatar.set_profile(&profile);
                name.set_text(&profile.name);
            }
        }
        while let Some(child) = self.content.first_child() {
            self.content.remove(&child);
        }
        while let Some(child) = self.nav_list.first_child() {
            self.nav_list.remove(&child);
        }
        self.nav_buttons.borrow_mut().clear();
        self.pages.borrow_mut().clear();
        self.built.set(false);
    }

    fn build(self: &Rc<Self>) {
        let account = self.account_page();
        let collections = self.collections_page();
        let details = self.details_page();
        let parental = self.parental_page();
        let addons = self.addons_page();
        let playback = self.playback_page();
        let plugins = self.plugins_page();
        let services = self.services_page();
        let usenet = self.usenet_page();
        let servers = self.servers_page();
        let catalog = self.catalog_page();
        let language = self.language_page();
        let fonts = self.fonts_page();
        let updates = self.updates_page();
        let debrid = self.debrid_page();
        let network = self.network_page();
        let about = self.about_page();
        let continuewatching = self.continue_watching_page();
        let streams = self.streams_settings_page();
        let licenses = self.licenses_page();
        for (id, page) in [
            ("account", account),
            ("collections", collections),
            ("details", details),
            ("parental", parental),
            ("addons", addons),
            ("playback", playback),
            ("plugins", plugins),
            ("services", services),
            ("usenet", usenet),
            ("servers", servers),
            ("catalog", catalog),
            ("language", language),
            ("fonts", fonts),
            ("updates", updates),
            ("debrid", debrid),
            ("network", network),
            ("about", about),
            ("continuewatching", continuewatching),
            ("streams", streams),
            ("licenses", licenses),
        ] {
            self.content.add_named(&page, Some(id));
            self.pages.borrow_mut().push((id.to_string(), page));
        }
        self.build_nav_list();
    }

    fn build_nav_list(self: &Rc<Self>) {
        while let Some(child) = self.nav_list.first_child() {
            self.nav_list.remove(&child);
        }
        self.nav_buttons.borrow_mut().clear();
        let query = self.nav_search.text().to_string().trim().to_lowercase();

        if !query.is_empty() {
            for id in SECTION_IDS {
                let label = tr(self.lang, id);
                if !label.to_lowercase().contains(&query) {
                    continue;
                }
                self.append_nav_item(id, label, false);
            }
            return;
        }

        let open = self.open_group.borrow().clone();
        for (group_id, sections) in GROUPS {
            let head = Button::new();
            head.add_css_class("nav-group-head");
            let row = GtkBox::new(Orientation::Horizontal, 10);
            row.set_direction(crate::gtk_ui::i18n::text_direction());
            let label = Label::new(Some(tr(self.lang, group_id)));
            label.set_hexpand(true);
            label.set_xalign(crate::gtk_ui::i18n::start_align());
            let chevron = Label::new(Some(if open.as_deref() == Some(*group_id) {
                "⌄"
            } else if crate::gtk_ui::i18n::text_direction() == gtk4::TextDirection::Rtl {
                "‹"
            } else {
                "›"
            }));
            chevron.add_css_class("muted");
            row.append(&label);
            row.append(&chevron);
            head.set_child(Some(&row));
            {
                let screen = self.clone();
                let group_id = (*group_id).to_string();
                head.connect_clicked(move |_| {
                    let current = screen.open_group.borrow().clone();
                    *screen.open_group.borrow_mut() =
                        if current.as_deref() == Some(group_id.as_str()) {
                            None
                        } else {
                            Some(group_id.clone())
                        };
                    screen.build_nav_list();
                });
            }
            self.nav_list.append(&head);
            if open.as_deref() == Some(*group_id) {
                for id in *sections {
                    self.append_nav_item(id, tr(self.lang, id), true);
                }
            }
        }
    }

    fn append_nav_item(self: &Rc<Self>, id: &str, label: &str, sub: bool) {
        let button = Button::with_label(label);
        button.add_css_class("sidebar-item");
        if sub {
            button.add_css_class("nav-sub");
        }
        button.set_halign(Align::Fill);
        {
            let screen = self.clone();
            let id = id.to_string();
            button.connect_clicked(move |_| screen.show(&id));
        }
        self.nav_list.append(&button);
        self.nav_buttons.borrow_mut().push((id.to_string(), button));
    }

    pub fn show_page(&self, id: &str) {
        self.show(id);
    }

    fn show(&self, id: &str) {
        self.content.set_visible_child_name(id);
        for (section, button) in self.nav_buttons.borrow().iter() {
            if section == id {
                button.add_css_class("active");
            } else {
                button.remove_css_class("active");
            }
        }
    }

    fn page(self: &Rc<Self>, title: &str) -> (GtkBox, GtkBox) {
        let page = GtkBox::new(Orientation::Vertical, 14);
        page.set_direction(crate::gtk_ui::i18n::text_direction());
        let heading = Label::new(Some(title));
        heading.add_css_class("screen-title");
        heading.set_xalign(crate::gtk_ui::i18n::start_align());
        heading.set_halign(Align::Fill);
        page.append(&heading);
        let body = GtkBox::new(Orientation::Vertical, 10);
        body.set_direction(crate::gtk_ui::i18n::text_direction());
        let scroll = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .vexpand(true)
            .child(&body)
            .build();
        page.append(&scroll);
        (page, body)
    }

    fn collections_page(self: &Rc<Self>) -> GtkBox {
        let (page, body) = self.page(tr(self.lang, "collections"));
        collections_editor::build(self.core.clone(), body);
        page
    }

    fn details_page(self: &Rc<Self>) -> GtkBox {
        let (page, body) = self.page(tr(self.lang, "details"));
        details_settings::build(self.core.clone(), body);
        page
    }

    fn language_page(self: &Rc<Self>) -> GtkBox {
        let (page, body) = self.page(tr(self.lang, "language"));
        shell_settings::build_language(self.core.clone(), body);
        page
    }

    fn catalog_page(self: &Rc<Self>) -> GtkBox {
        let (page, body) = self.page(tr(self.lang, "catalog"));
        shell_settings::build_catalog(self.core.clone(), body);
        page
    }

    fn parental_page(self: &Rc<Self>) -> GtkBox {
        let (page, body) = self.page(tr(self.lang, "parental"));
        parental_settings::build(self.core.clone(), body);
        page
    }

    fn services_page(self: &Rc<Self>) -> GtkBox {
        let (page, body) = self.page(tr(self.lang, "services"));
        services_settings::build_services(self.core.clone(), self.root.clone(), body);
        page
    }

    fn usenet_page(self: &Rc<Self>) -> GtkBox {
        let (page, body) = self.page(tr(self.lang, "usenet"));
        usenet_settings::build(self.core.clone(), body, self.on_usenet_play.clone());
        page
    }

    fn debrid_page(self: &Rc<Self>) -> GtkBox {
        let (page, body) = self.page(tr(self.lang, "debrid"));
        services_settings::build_debrid(self.core.clone(), body);
        page
    }

    fn account_page(self: &Rc<Self>) -> GtkBox {
        let (page, body) = self.page(tr(self.lang, "account"));
        let state_line = Label::new(None);
        let email_line = Label::new(None);
        let sync_line = Label::new(None);
        let hint = Label::new(None);
        hint.add_css_class("muted");
        hint.set_wrap(true);
        hint.set_max_width_chars(80);
        hint.set_xalign(crate::gtk_ui::i18n::start_align());
        hint.set_halign(Align::Fill);
        for line in [&state_line, &email_line, &sync_line, &hint] {
            line.set_xalign(crate::gtk_ui::i18n::start_align());
            line.set_halign(Align::Fill);
            line.set_selectable(true);
            body.append(line);
        }
        let note = Label::new(Some(&t(
            "تسجيل الدخول يفعّل المزامنة بين هذا الجهاز وحساب Nuvio (بروفايلات، إضافات، مكتبة، إعدادات).",
        )));
        note.add_css_class("muted");
        note.set_wrap(true);
        note.set_max_width_chars(80);
        note.set_xalign(crate::gtk_ui::i18n::start_align());
        note.set_halign(Align::Fill);
        body.append(&note);

        let email = Entry::new();
        email.set_placeholder_text(Some(&t("البريد الإلكتروني")));
        let password = Entry::new();
        password.set_placeholder_text(Some(&t("كلمة المرور")));
        password.set_visibility(false);
        let sign_in = Button::with_label(&t("تسجيل الدخول"));
        sign_in.add_css_class("primary");
        let sign_up = Button::with_label(&t("إنشاء حساب"));
        sign_up.add_css_class("secondary");
        let sign_out = Button::with_label(&t("تسجيل الخروج"));
        sign_out.add_css_class("secondary");
        let sync_now = Button::with_label(&t("مزامنة الآن"));
        sync_now.add_css_class("secondary");
        let message = Label::new(None);
        message.add_css_class("muted");
        message.set_wrap(true);
        message.set_xalign(crate::gtk_ui::i18n::start_align());
        message.set_halign(Align::Fill);
        let actions = GtkBox::new(Orientation::Horizontal, 8);
        actions.set_direction(crate::gtk_ui::i18n::text_direction());
        actions.append(&sync_now);
        actions.append(&sign_out);
        actions.append(&sign_up);
        actions.append(&sign_in);
        body.append(&email);
        body.append(&password);
        body.append(&actions);
        body.append(&message);

        let reload: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
        let slot = reload.clone();
        let reload_fn: Rc<dyn Fn()> = {
            let core = self.core.clone();
            let state_line = state_line.clone();
            let email_line = email_line.clone();
            let sync_line = sync_line.clone();
            let hint = hint.clone();
            let sync_now = sync_now.clone();
            Rc::new(move || {
                let status = core.account.status();
                state_line.set_text(&crate::gtk_ui::i18n::t_fmt(
                    "الحالة: {} · {}",
                    &[
                        format!("{}", status.state),
                        (if status.signed_in {
                            t("مسجّل")
                        } else {
                            t("غير مسجّل")
                        })
                        .to_string(),
                    ],
                ));
                email_line.set_text(&crate::gtk_ui::i18n::t_fmt(
                    "البريد: {}",
                    &[status.email.clone().unwrap_or_else(|| "—".into())],
                ));
                sync_line.set_text(&crate::gtk_ui::i18n::t_fmt(
                    "آخر مزامنة: {} · معلّق: {}",
                    &[
                        format!("{}", status.last_sync_epoch_ms),
                        format!("{}", status.pending),
                    ],
                ));
                sync_now.set_sensitive(status.signed_in);
                hint.set_text(&if status.signed_in {
                    String::new()
                } else if status.configured {
                    t("لا توجد جلسة محفوظة على هذا الجهاز (نُفّذ تسجيل خروج أو انتهت الجلسة). سجّل الدخول مجددًا؛ بياناتك المحلية وتغييراتك المعلّقة محفوظة وستُزامن بعد الدخول.")
                } else {
                    t("خادم الحساب غير مهيّأ في هذه النسخة؛ لا يمكن تسجيل الدخول.")
                });
            })
        };
        reload_fn();
        *slot.borrow_mut() = Some(reload_fn.clone());

        {
            let core = self.core.clone();
            let email = email.clone();
            let password = password.clone();
            let message = message.clone();
            let reload = reload_fn.clone();
            sign_in.connect_clicked(move |_| {
                let (user, pass) = (email.text().to_string(), password.text().to_string());
                if user.trim().is_empty() || pass.is_empty() {
                    message.set_text(&t("أدخل البريد وكلمة المرور."));
                    return;
                }
                message.set_text(&t("جارٍ تسجيل الدخول…"));
                let core = core.clone();
                let message = message.clone();
                let reload = reload.clone();
                run_blocking(
                    "nuvio-sign-in",
                    {
                        let core = core.clone();
                        move || {
                            core.runtime.block_on(async {
                                core.account
                                    .sign_in(&user, &pass)
                                    .await
                                    .map_err(|e| e.to_string())?;
                                let _ = core
                                    .account
                                    .sync(core.active_profile(), false)
                                    .await
                                    .map_err(|e| e.to_string())?;
                                Ok::<(), String>(())
                            })
                        }
                    },
                    move |result| match result {
                        Ok(()) => {
                            message.set_text(&t("تم تسجيل الدخول والمزامنة."));
                            core.addons.invalidate();
                            reload();
                        }
                        Err(error) => message.set_text(&crate::gtk_ui::i18n::t_fmt(
                            "تعذّر الدخول: {}",
                            &[format!("{}", error)],
                        )),
                    },
                );
            });
        }
        {
            let core = self.core.clone();
            let email = email.clone();
            let password = password.clone();
            let message = message.clone();
            let reload = reload_fn.clone();
            sign_up.connect_clicked(move |_| {
                let (user, pass) = (email.text().to_string(), password.text().to_string());
                if user.trim().is_empty() || pass.is_empty() {
                    message.set_text(&t("أدخل البريد وكلمة المرور."));
                    return;
                }
                message.set_text(&t("جارٍ إنشاء الحساب…"));
                let core = core.clone();
                let message = message.clone();
                let reload = reload.clone();
                run_blocking(
                    "nuvio-sign-up",
                    move || {
                        core.runtime
                            .block_on(core.account.sign_up(&user, &pass))
                            .map_err(|e| e.to_string())
                    },
                    move |result| match result {
                        Ok(true) => {
                            message.set_text(&t("تم إنشاء الحساب وتسجيل الدخول."));
                            reload();
                        }
                        Ok(false) => message.set_text(&t("تحقّق من بريدك لتأكيد الحساب.")),
                        Err(error) => message.set_text(&crate::gtk_ui::i18n::t_fmt(
                            "تعذّر الإنشاء: {}",
                            &[format!("{}", error)],
                        )),
                    },
                );
            });
        }
        {
            let core = self.core.clone();
            let message = message.clone();
            let reload = reload_fn.clone();
            sign_out.connect_clicked(move |_| {
                message.set_text(&t("جارٍ الخروج…"));
                let core = core.clone();
                let message = message.clone();
                let reload = reload.clone();
                run_blocking(
                    "nuvio-sign-out",
                    move || core.runtime.block_on(core.account.sign_out()),
                    move |_| {
                        message.set_text(&t("تم تسجيل الخروج."));
                        reload();
                    },
                );
            });
        }
        {
            let core = self.core.clone();
            let message = message.clone();
            let reload = reload_fn.clone();
            sync_now.connect_clicked(move |_| {
                message.set_text(&t("جارٍ المزامنة…"));
                let core = core.clone();
                let core_done = core.clone();
                let message = message.clone();
                let reload = reload.clone();
                run_blocking(
                    "nuvio-sync-now",
                    move || {
                        core.runtime
                            .block_on(core.account.sync(core.active_profile(), false))
                            .map_err(|e| e.to_string())
                    },
                    move |result| match result {
                        Ok(report) => {
                            message.set_text(&crate::gtk_ui::i18n::t_fmt(
                                "تمت المزامنة: أُرسل {} واستُقبل {} (تغيّرت: {})",
                                &[
                                    format!("{}", report.sent),
                                    format!("{}", report.received),
                                    format!(
                                        "{}",
                                        if report.changed.is_empty() {
                                            t("لا شيء")
                                        } else {
                                            report.changed.join(", ")
                                        }
                                    ),
                                ],
                            ));
                            if report
                                .changed
                                .iter()
                                .any(|key| key == "addons" || key == "profiles")
                            {
                                core_done.addons.invalidate();
                            }
                            reload();
                        }
                        Err(error) => message.set_text(&crate::gtk_ui::i18n::t_fmt(
                            "تعذّرت المزامنة: {}",
                            &[format!("{}", error)],
                        )),
                    },
                );
            });
        }
        page
    }

    fn addons_page(self: &Rc<Self>) -> GtkBox {
        let (page, body) = self.page(tr(self.lang, "addons"));
        let profile = self.core.active_profile();
        let addons = self.core.app_store.addons(profile).unwrap_or_default();
        let scrapers = self.core.plugins.view(profile).scrapers.len();
        let catalogs: usize = addons
            .iter()
            .filter(|addon| addon.enabled)
            .map(|addon| {
                addon
                    .summary
                    .as_ref()
                    .map(|summary| summary.catalogs)
                    .unwrap_or(0)
            })
            .sum();

        // Original: three stat cards above the install box.
        let stats = GtkBox::new(Orientation::Horizontal, 10);
        stats.set_direction(crate::gtk_ui::i18n::text_direction());
        stats.set_halign(Align::Fill);
        for (value, caption) in [
            (catalogs.to_string(), t("كتالوجات")),
            (scrapers.to_string(), t("سكربتات")),
            (addons.len().to_string(), t("الإضافات")),
        ] {
            let card = GtkBox::new(Orientation::Vertical, 2);
            card.add_css_class("stat-card");
            card.set_hexpand(true);
            let number = Label::new(Some(&value));
            number.add_css_class("stat-value");
            let label = Label::new(Some(&caption));
            label.add_css_class("muted");
            label.add_css_class("small");
            card.append(&number);
            card.append(&label);
            stats.append(&card);
        }
        body.append(&stats);

        let install_title = Label::new(Some(&t("إضافة إضافة")));
        install_title.add_css_class("row-title");
        install_title.set_xalign(crate::gtk_ui::i18n::start_align());
        install_title.set_halign(Align::Fill);
        body.append(&install_title);
        let install = GtkBox::new(Orientation::Horizontal, 8);
        install.set_direction(crate::gtk_ui::i18n::text_direction());
        let entry = Entry::new();
        entry.set_placeholder_text(Some("https://…/manifest.json"));
        entry.set_hexpand(true);
        let add = Button::with_label(&t("تثبيت"));
        add.add_css_class("primary");
        install.append(&add);
        install.append(&entry);
        body.append(&install);
        let status = Label::new(None);
        status.add_css_class("muted");
        status.set_xalign(crate::gtk_ui::i18n::start_align());
        status.set_halign(Align::Fill);
        body.append(&status);

        let list_title = Label::new(Some(&t("الإضافات المثبتة")));
        list_title.add_css_class("row-title");
        list_title.set_xalign(crate::gtk_ui::i18n::start_align());
        list_title.set_halign(Align::Fill);
        list_title.set_margin_top(10);
        body.append(&list_title);
        let list = GtkBox::new(Orientation::Vertical, 8);
        list.set_direction(crate::gtk_ui::i18n::text_direction());
        body.append(&list);

        let reload: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
        {
            let screen = self.clone();
            let entry = entry.clone();
            let status = status.clone();
            let reload = reload.clone();
            add.connect_clicked(move |_| {
                let url = entry.text().to_string();
                if url.trim().is_empty() {
                    status.set_text(&t("أدخل رابط manifest أولاً."));
                    return;
                }
                status.set_text(&t("جارٍ التحقق…"));
                let core = screen.core.clone();
                let status_done = status.clone();
                let reload = reload.clone();
                run_blocking(
                    "nuvio-addon-install",
                    move || {
                        core.runtime.block_on(async {
                            let manifest = nuvio_app::services::addons::fetch_manifest(
                                &core.client,
                                &url,
                                true,
                            )
                            .await?;
                            core.addons.remember(manifest.clone()).await;
                            let summary = nuvio_app::services::addons::summary_of(&manifest);
                            match core.app_store.install_addon(
                                core.active_profile(),
                                &manifest.transport_url,
                                summary,
                            ) {
                                Ok(Ok(())) => Ok(()),
                                Ok(Err(error)) => Err(error.to_string()),
                                Err(error) => Err(error.to_string()),
                            }
                        })
                    },
                    move |result| match result {
                        Ok(()) => {
                            status_done.set_text(&t("تم التثبيت."));
                            if let Some(reload) = reload.borrow().as_ref() {
                                reload();
                            }
                        }
                        Err(error) => status_done.set_text(&crate::gtk_ui::i18n::t_fmt(
                            "تعذّر التثبيت: {}",
                            &[format!("{}", error)],
                        )),
                    },
                );
            });
        }

        let screen = self.clone();
        let list_arc = list.clone();
        let slot = reload.clone();
        let status = status.clone();
        let reload_fn = Rc::new(move || {
            while let Some(child) = list_arc.first_child() {
                list_arc.remove(&child);
            }
            let profile = screen.core.active_profile();
            let Ok(addons) = screen.core.app_store.addons(profile) else {
                return;
            };
            if addons.is_empty() {
                let empty = Label::new(Some(&t("لا إضافات مثبتة.")));
                empty.add_css_class("muted");
                empty.set_xalign(crate::gtk_ui::i18n::start_align());
                empty.set_halign(Align::Fill);
                list_arc.append(&empty);
                return;
            }
            for addon in addons {
                let card = GtkBox::new(Orientation::Vertical, 10);
                card.set_direction(crate::gtk_ui::i18n::text_direction());
                card.add_css_class("addon-card");
                let top = GtkBox::new(Orientation::Horizontal, 12);
                top.set_direction(crate::gtk_ui::i18n::text_direction());
                let toggle = Switch::new();
                toggle.set_active(addon.enabled);
                let key = nuvio_store::profiles::addon_key(&addon.manifest_url);
                {
                    let core = screen.core.clone();
                    let key = key.clone();
                    let reload = slot.clone();
                    toggle.connect_state_set(move |_, active| {
                        let _ =
                            core.app_store
                                .set_addon_enabled(core.active_profile(), &key, active);
                        core.addons.invalidate();
                        if let Some(reload) = reload.borrow().as_ref() {
                            reload();
                        }
                        glib::Propagation::Proceed
                    });
                }
                let logo = gtk4::Picture::new();
                logo.set_content_fit(ContentFit::Contain);
                logo.set_size_request(crate::gtk_ui::px(56), crate::gtk_ui::px(56));
                logo.add_css_class("addon-logo");
                if let Some(url) = addon
                    .summary
                    .as_ref()
                    .and_then(|summary| summary.logo.as_deref())
                    .filter(|url| !url.trim().is_empty())
                {
                    image_loader::load_image_async(&logo, Some(url));
                }
                let info = GtkBox::new(Orientation::Vertical, 4);
                info.set_direction(crate::gtk_ui::i18n::text_direction());
                info.set_hexpand(true);
                let summary = addon.summary.clone().unwrap_or_default();
                let fallback_name = reqwest::Url::parse(&addon.manifest_url)
                    .ok()
                    .and_then(|url| url.host_str().map(str::to_string))
                    .unwrap_or_else(|| addon.manifest_url.clone());
                let display_name = if summary.name.trim().is_empty() {
                    fallback_name
                } else {
                    summary.name.clone()
                };
                let name = Label::new(Some(&format!("{} — {}", display_name, summary.version)));
                name.add_css_class("addon-name");
                name.set_xalign(crate::gtk_ui::i18n::start_align());
                name.set_halign(Align::Fill);
                name.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                info.append(&name);
                let domain = reqwest::Url::parse(&addon.manifest_url)
                    .ok()
                    .and_then(|url| url.host_str().map(str::to_string))
                    .unwrap_or_else(|| addon.manifest_url.clone());
                let domain_label = Label::new(Some(&domain));
                domain_label.add_css_class("muted");
                domain_label.add_css_class("small");
                domain_label.set_xalign(crate::gtk_ui::i18n::start_align());
                domain_label.set_halign(Align::Fill);
                info.append(&domain_label);
                if !summary.description.trim().is_empty() {
                    let description = Label::new(Some(&summary.description));
                    description.add_css_class("muted");
                    description.set_wrap(true);
                    description.set_max_width_chars(90);
                    description.set_xalign(crate::gtk_ui::i18n::start_align());
                    description.set_halign(Align::Fill);
                    info.append(&description);
                }
                let badges = FlowBox::new();
                badges.set_direction(crate::gtk_ui::i18n::text_direction());
                badges.set_selection_mode(gtk4::SelectionMode::None);
                badges.set_column_spacing(4);
                let mut labels: Vec<(String, bool)> = vec![(t("نشط"), addon.enabled)];
                for kind in &summary.types {
                    let label = match kind.as_str() {
                        "movie" => t("فيلم"),
                        "series" => t("مسلسل"),
                        "tv" => t("قابل للهبوط"),
                        _ => t("إضافي"),
                    };
                    labels.push((label, true));
                }
                for (text, active) in labels {
                    let badge = Label::new(Some(&text));
                    badge.add_css_class("addon-badge");
                    if active {
                        badge.add_css_class("active");
                    }
                    let child = FlowBoxChild::new();
                    child.set_child(Some(&badge));
                    child.set_focusable(false);
                    badges.insert(&child, -1);
                }
                info.append(&badges);
                top.append(&toggle);
                top.append(&logo);
                top.append(&info);
                card.append(&top);

                let bottom = GtkBox::new(Orientation::Horizontal, 8);
                bottom.set_direction(crate::gtk_ui::i18n::text_direction());
                let count = Label::new(Some(&crate::gtk_ui::i18n::t_fmt(
                    "▼ {} كتالوج",
                    &[format!("{}", summary.catalogs)],
                )));
                count.add_css_class("muted");
                count.add_css_class("small");
                count.set_hexpand(true);
                count.set_xalign(crate::gtk_ui::i18n::start_align());
                bottom.append(&count);
                for (text, tooltip) in [
                    ("×", t("حذف")),
                    ("⚙", t("تفاصيل")),
                    ("↻", t("تحديث")),
                    ("↓", t("تحريك للأسفل")),
                    ("↑", t("تحريك للأعلى")),
                ] {
                    let button = Button::with_label(text);
                    button.add_css_class("icon-action");
                    button.set_tooltip_text(Some(&tooltip));
                    let core = screen.core.clone();
                    let key = key.clone();
                    let reload = slot.clone();
                    let status = status.clone();
                    let manifest_url = addon.manifest_url.clone();
                    let action = tooltip;
                    button.connect_clicked(move |_| {
                        let profile = core.active_profile();
                        if action == t("حذف") {
                            let _ = core.app_store.remove_addon(profile, &key);
                        } else if action == t("تفاصيل") {
                            status.set_text(&manifest_url);
                        } else if action == t("تحديث") {
                        } else if action == t("تحريك للأسفل") {
                            let _ = core.app_store.move_addon(profile, &key, 1);
                        } else {
                            let _ = core.app_store.move_addon(profile, &key, -1);
                        }
                        core.addons.invalidate();
                        if let Some(reload) = reload.borrow().as_ref() {
                            reload();
                        }
                    });
                    bottom.append(&button);
                }
                card.append(&bottom);
                list_arc.append(&card);
            }
        });
        *reload.borrow_mut() = Some(reload_fn.clone());
        reload_fn();
        page
    }

    fn playback_page(self: &Rc<Self>) -> GtkBox {
        let (page, body) = self.page(tr(self.lang, "playback"));
        let settings = self
            .core
            .app_store
            .profile_settings(self.core.active_profile())
            .unwrap_or_default();

        let enhance_labels = [
            t("إيقاف"),
            t("تحسين الأفلام"),
            t("Anime4K (سريع)"),
            t("Anime4K (جودة)"),
        ];
        let enhance_values = ["off", "movies", "animeFast", "animeQuality"];
        let current = enhance_values
            .iter()
            .position(|value| *value == settings.player.video_enhancement)
            .unwrap_or(0);
        let enhance_refs: Vec<&str> = enhance_labels.iter().map(|s| s.as_str()).collect();
        let enhance = DropDown::from_strings(&enhance_refs);
        enhance.set_selected(current as u32);
        {
            let core = self.core.clone();
            enhance.connect_selected_notify(move |drop| {
                let value = enhance_values[drop.selected() as usize].to_string();
                let _ = core
                    .app_store
                    .update_profile_settings(core.active_profile(), |settings| {
                        settings.player.video_enhancement = value;
                    });
            });
        }
        body.append(&row(&t("تحسين الصورة"), &enhance));

        let sizes = ["Fit", "Fill", "Zoom", "Stretch"];
        let current = sizes
            .iter()
            .position(|value| *value == settings.player.resize_mode)
            .unwrap_or(0);
        let resize = DropDown::from_strings(&sizes);
        resize.set_selected(current as u32);
        {
            let core = self.core.clone();
            resize.connect_selected_notify(move |drop| {
                let value = sizes[drop.selected() as usize].to_string();
                let _ = core
                    .app_store
                    .update_profile_settings(core.active_profile(), |settings| {
                        settings.player.resize_mode = value;
                    });
            });
        }
        body.append(&row(&t("ملء الشاشة/النسبة"), &resize));

        // VyseTV's "user sources only": hide the built-in Knaben and Easynews groups.
        let user_sources_only = Switch::new();
        user_sources_only.set_active(settings.player.user_sources_only);
        {
            let core = self.core.clone();
            user_sources_only.connect_state_set(move |_, active| {
                let _ = core
                    .app_store
                    .update_profile_settings(core.active_profile(), |settings| {
                        settings.player.user_sources_only = active;
                    });
                glib::Propagation::Proceed
            });
        }
        body.append(&row(&t("مصادر المستخدم فقط"), &user_sources_only));
        let sources_note = Label::new(Some(&t(
            "يخفي المصادر المدمجة (Knaben وEasynews) من نافذة المصادر، فتبقى إضافاتك والسكريبتات وUsenet فقط. يُطبّق عند فتح المصادر من جديد.",
        )));
        sources_note.add_css_class("muted");
        sources_note.set_wrap(true);
        sources_note.set_max_width_chars(90);
        sources_note.set_xalign(1.0);
        sources_note.set_halign(Align::Fill);
        body.append(&sources_note);

        // Preferred audio/subtitle languages (BCP-47 or "device"/"none").
        let audio_lang = Entry::new();
        audio_lang.set_placeholder_text(Some(&t("لغة الصوت: ar أو device")));
        audio_lang.set_text(&settings.player.preferred_audio_language);
        let sub_lang = Entry::new();
        sub_lang.set_placeholder_text(Some(&t("لغة الترجمة: ar أو none")));
        sub_lang.set_text(&settings.player.preferred_subtitle_language);
        let save_langs = Button::with_label(&t("حفظ اللغات"));
        save_langs.add_css_class("secondary");
        {
            let core = self.core.clone();
            let audio_lang = audio_lang.clone();
            let sub_lang = sub_lang.clone();
            save_langs.connect_clicked(move |_| {
                let audio = audio_lang.text().trim().to_string();
                let subtitles = sub_lang.text().trim().to_string();
                let _ = core
                    .app_store
                    .update_profile_settings(core.active_profile(), |settings| {
                        settings.player.preferred_audio_language = audio;
                        settings.player.preferred_subtitle_language = subtitles;
                    });
            });
        }
        let lang_row = GtkBox::new(Orientation::Horizontal, 8);
        lang_row.set_direction(crate::gtk_ui::i18n::text_direction());
        lang_row.append(&save_langs);
        lang_row.append(&sub_lang);
        lang_row.append(&audio_lang);
        body.append(&lang_row);

        // Automatic subtitle sync when an addon subtitle is picked (per profile).
        {
            let auto_sync = Switch::new();
            auto_sync.set_active(settings.player.subtitle.auto_sync_enabled);
            body.append(&row(&t("مزامنة الترجمة تلقائياً عند اختيارها"), &auto_sync));
            let core = self.core.clone();
            auto_sync.connect_state_set(move |_, active| {
                let _ = core
                    .app_store
                    .update_profile_settings(core.active_profile(), |settings| {
                        settings.player.subtitle.auto_sync_enabled = active;
                    });
                glib::Propagation::Proceed
            });
        }

        // Sync by the words spoken (Whisper): device-local switch + one-time model download.
        {
            let model = nuvio_app::whisper::WhisperModel::for_device();
            let dir = nuvio_app::whisper::model_dir(&self.core.app_store.dir());
            let offered = nuvio_app::whisper::whisper_offered();
            let downloaded = nuvio_app::whisper::find_model(&dir, model).is_some();
            let enabled = self.core.app_store.subtitle_sync_ai().unwrap_or(false);
            let whisper_status = Label::new(Some(
                &(if !offered {
                    t("غير متاح في هذه النسخة (مكتبة التعرف على الكلمات غير موجودة).")
                } else if downloaded {
                    t("نموذج الكلمات مُنزَّل على هذا الجهاز. لا يخرج شيء من الجهاز.")
                } else {
                    t("لم يُنزَّل نموذج الكلمات بعد؛ بدونه تُستخدم الفروق الصوتية فقط.")
                }),
            ));
            whisper_status.add_css_class("muted");
            whisper_status.set_xalign(crate::gtk_ui::i18n::start_align());
            whisper_status.set_halign(Align::Fill);
            let whisper_cancel = Arc::new(AtomicBool::new(false));
            let whisper_toggle = Switch::new();
            whisper_toggle.set_active(enabled);
            whisper_toggle.set_sensitive(offered);
            body.append(&row(
                &t("مزامنة الترجمة بالكلمات المنطوقة"),
                &whisper_toggle,
            ));
            body.append(&whisper_status);
            let download_btn = Button::with_label(&crate::gtk_ui::i18n::t_fmt(
                "تنزيل نموذج {} ({})",
                &[format!("{}", model.name), format!("{}", model.size_text())],
            ));
            download_btn.add_css_class("secondary");
            download_btn.set_visible(offered && !downloaded);
            body.append(&download_btn);
            let delete_btn = Button::with_label(&t("حذف نموذج الكلمات"));
            delete_btn.add_css_class("secondary");
            delete_btn.set_visible(downloaded);
            body.append(&delete_btn);
            {
                let core = self.core.clone();
                let status_done = whisper_status.clone();
                let cancel = whisper_cancel.clone();
                whisper_toggle.connect_state_set(move |_, active| {
                    let _ = core.app_store.set_subtitle_sync_ai(active);
                    if !active {
                        cancel.store(true, Ordering::Relaxed);
                    }
                    status_done.set_text(
                        &(if active {
                            t("سيُستخدم النموذج عند مزامنة الترجمة بالصوت.")
                        } else {
                            t("متوقف.")
                        }),
                    );
                    glib::Propagation::Proceed
                });
            }
            {
                let core = self.core.clone();
                let status_done = whisper_status.clone();
                let toggle_done = whisper_toggle.clone();
                let download_done = download_btn.clone();
                let delete_done = delete_btn.clone();
                let cancel = whisper_cancel.clone();
                let progress = Arc::new(Mutex::new(0.0f64));
                let result: Arc<Mutex<Option<Result<(), String>>>> = Arc::new(Mutex::new(None));
                download_btn.connect_clicked(move |_| {
                    download_done.set_sensitive(false);
                    status_done.set_text(&t("جارٍ تنزيل نموذج الكلمات…"));
                    cancel.store(false, Ordering::Relaxed);
                    let dir = nuvio_app::whisper::model_dir(&core.app_store.dir());
                    let progress_worker = progress.clone();
                    let result_worker = result.clone();
                    let cancel_thread = cancel.clone();
                    let status_poll = status_done.clone();
                    let toggle_poll = toggle_done.clone();
                    let download_poll = download_done.clone();
                    let delete_poll = delete_done.clone();
                    let progress_poll = progress.clone();
                    let result_poll = result.clone();
                    let core_poll = core.clone();
                    std::thread::spawn(move || {
                        let progress_cb = progress_worker.clone();
                        let downloaded = nuvio_app::whisper::download_model(
                            &dir,
                            model,
                            &cancel_thread,
                            &move |value| {
                                if let Ok(mut slot) = progress_cb.lock() {
                                    *slot = value;
                                }
                            },
                        );
                        if let Ok(mut slot) = result_worker.lock() {
                            *slot = Some(downloaded.map(|_| ()));
                        }
                    });
                    glib::timeout_add_local(std::time::Duration::from_millis(150), move || {
                        let done = result_poll.lock().ok().and_then(|slot| slot.clone());
                        match done {
                            None => {
                                let value = progress_poll.lock().map(|slot| *slot).unwrap_or(0.0);
                                status_poll.set_text(&crate::gtk_ui::i18n::t_fmt(
                                    "جارٍ تنزيل نموذج الكلمات… {}%",
                                    &[format!("{}", (value * 100.0) as i64)],
                                ));
                                glib::ControlFlow::Continue
                            }
                            Some(Ok(())) => {
                                let _ = core_poll.app_store.set_subtitle_sync_ai(true);
                                toggle_poll.set_active(true);
                                download_poll.set_visible(false);
                                download_poll.set_sensitive(true);
                                delete_poll.set_visible(true);
                                status_poll.set_text(&t(
                                    "تم تنزيل النموذج. ستُستخدم الكلمات عند المزامنة بالصوت.",
                                ));
                                glib::ControlFlow::Break
                            }
                            Some(Err(error)) => {
                                download_poll.set_sensitive(true);
                                status_poll.set_text(&crate::gtk_ui::i18n::t_fmt(
                                    "تعذّر التنزيل: {}",
                                    &[format!("{}", error)],
                                ));
                                glib::ControlFlow::Break
                            }
                        }
                    });
                });
            }
            {
                let core = self.core.clone();
                let status_done = whisper_status.clone();
                let toggle_done = whisper_toggle.clone();
                let download_done = download_btn.clone();
                let delete_done = delete_btn.clone();
                delete_btn.connect_clicked(move |_| {
                    let model = nuvio_app::whisper::WhisperModel::for_device();
                    let dir = nuvio_app::whisper::model_dir(&core.app_store.dir());
                    match nuvio_app::whisper::delete_model(&dir, model) {
                        Ok(()) => {
                            let _ = core.app_store.set_subtitle_sync_ai(false);
                            toggle_done.set_active(false);
                            delete_done.set_visible(false);
                            download_done.set_visible(true);
                            status_done.set_text(&t("حُذف النموذج. ستُستخدم الفروق الصوتية فقط."));
                        }
                        Err(error) => status_done.set_text(&crate::gtk_ui::i18n::t_fmt(
                            "تعذّر الحذف: {}",
                            &[format!("{}", error)],
                        )),
                    }
                });
            }
        }

        // Grouped player settings (the original's Playback sub-pages), all backed by the
        // same profile fields the original uses.
        {
            let settings = self
                .core
                .app_store
                .profile_settings(self.core.active_profile())
                .unwrap_or_default();
            let core = &self.core;
            body.append(&section_label(&t("المشغّل")));
            body.append(&choice_row(
                core,
                &t("أولوية فك الترميز"),
                &["0", "1", "2"],
                &[t("العتاد فقط"), t("العتاد أولًا"), t("البرمجيات فقط")],
                &settings.player.decoder_priority.to_string(),
                |s, v| s.player.decoder_priority = v.parse().unwrap_or(1),
            ));
            #[cfg(target_os = "linux")]
            let (vsr_label, hdr_label) = (t("تحسين الدقة الفائق"), t("تحسين HDR"));
            #[cfg(not(target_os = "linux"))]
            let (vsr_label, hdr_label) = (t("NVIDIA RTX تحسين فائق"), t("NVIDIA RTX HDR"));
            body.append(&bool_row(
                core,
                &vsr_label,
                settings.player.nvidia_rtx_super_resolution,
                |s, v| s.player.nvidia_rtx_super_resolution = v,
            ));
            body.append(&bool_row(
                core,
                &hdr_label,
                settings.player.nvidia_rtx_hdr,
                |s, v| s.player.nvidia_rtx_hdr = v,
            ));
            body.append(&choice_row(
                core,
                &t("تنعيم الحركة"),
                &["off", "steady", "fluid"],
                &[t("إيقاف"), t("ثابت"), t("انسيابي")],
                &settings.player.motion_smoothing,
                |s, v| s.player.motion_smoothing = v,
            ));
            body.append(&section_label(&t("التخطي")));
            body.append(&bool_row(
                core,
                &t("تخطي المقدمات"),
                settings.player.skip_segments_enabled,
                |s, v| s.player.skip_segments_enabled = v,
            ));
            body.append(&bool_row(
                core,
                &t("تخطي الأنمي (Anime-Skip)"),
                settings.player.anime_skip_enabled,
                |s, v| s.player.anime_skip_enabled = v,
            ));
            body.append(&bool_row(
                core,
                &t("إرسال توقيتات المقدمة"),
                settings.player.intro_submit_enabled,
                |s, v| s.player.intro_submit_enabled = v,
            ));
            body.append(&section_label(&t("الحلقة التالية")));
            body.append(&bool_row(
                core,
                &t("تشغيل الحلقة التالية تلقائيًا"),
                settings.player.auto_play_next_episode_enabled,
                |s, v| s.player.auto_play_next_episode_enabled = v,
            ));
            body.append(&bool_row(
                core,
                &t("الرجوع عند فشل التالية"),
                settings.player.auto_play_next_episode_fallback_enabled,
                |s, v| s.player.auto_play_next_episode_fallback_enabled = v,
            ));
            body.append(&bool_row(
                core,
                &t("تفضيل مجموعة الحلقات (binge)"),
                settings.player.auto_play_prefer_binge_group,
                |s, v| s.player.auto_play_prefer_binge_group = v,
            ));
            body.append(&bool_row(
                core,
                &t("إعادة استخدام مجموعة الحلقات"),
                settings.player.auto_play_reuse_binge_group,
                |s, v| s.player.auto_play_reuse_binge_group = v,
            ));
            body.append(&bool_row(
                core,
                &t("تحميل مصادر الحلقة التالية مسبقًا"),
                settings.player.preload_next_episode_sources,
                |s, v| s.player.preload_next_episode_sources = v,
            ));
            body.append(&choice_row(
                core,
                &t("عتبة الحلقة التالية"),
                &["PERCENTAGE", "MINUTES_BEFORE_END"],
                &[t("نسبة المشاهدة"), t("دقائق قبل النهاية")],
                &settings.player.next_episode_threshold_mode,
                |s, v| s.player.next_episode_threshold_mode = v,
            ));
            body.append(&float_row(
                core,
                &t("عتبة النسبة (%)"),
                settings.player.next_episode_threshold_percent,
                |s, v| s.player.next_episode_threshold_percent = v,
            ));
            body.append(&float_row(
                core,
                &t("عتبة الدقائق"),
                settings.player.next_episode_threshold_minutes,
                |s, v| s.player.next_episode_threshold_minutes = v,
            ));
            body.append(&section_label(&t("الواجهة")));
            body.append(&bool_row(
                core,
                &t("عناوين الفصول"),
                settings.player.chapter_title_enabled,
                |s, v| s.player.chapter_title_enabled = v,
            ));
            body.append(&bool_row(
                core,
                &t("الضغط المطوّل للتسريع"),
                settings.player.hold_to_speed_enabled,
                |s, v| s.player.hold_to_speed_enabled = v,
            ));
            body.append(&float_row(
                core,
                &t("مضاعف الضغط المطوّل"),
                settings.player.hold_to_speed_value,
                |s, v| s.player.hold_to_speed_value = v,
            ));
            body.append(&int_row(
                core,
                &t("نسبة اعتباره مشاهَدًا (%)"),
                settings.player.watched_percent,
                |s, v| s.player.watched_percent = v,
            ));
            body.append(&section_label(&t("الصوت")));
            body.append(&bool_row(
                core,
                &t("تذكّر تأخير الصوت لكل جهاز"),
                settings.player.remember_audio_delay_per_device,
                |s, v| s.player.remember_audio_delay_per_device = v,
            ));
            body.append(&bool_row(
                core,
                &t("حفظ تضخيم الصوت"),
                settings.player.persist_audio_amplification,
                |s, v| s.player.persist_audio_amplification = v,
            ));
            body.append(&int_row(
                core,
                &t("تضخيم الصوت (dB)"),
                settings.player.audio_amplification_db,
                |s, v| s.player.audio_amplification_db = v,
            ));
            body.append(&bool_row(
                core,
                &t("مزج الصوت (downmix)"),
                settings.player.downmix_enabled,
                |s, v| s.player.downmix_enabled = v,
            ));
            body.append(&bool_row(
                core,
                &t("الحفاظ على الأصلي عند المزج"),
                settings.player.maintain_original_audio_on_downmix,
                |s, v| s.player.maintain_original_audio_on_downmix = v,
            ));
            body.append(&bool_row(
                core,
                &t("تمرير الصوت كما هو (passthrough)"),
                settings.player.audio_passthrough,
                |s, v| s.player.audio_passthrough = v,
            ));
            body.append(&choice_row(
                core,
                &t("قنوات الإخراج"),
                &["2.0", "5.1", "7.0", "7.1"],
                &[
                    "2.0".to_string(),
                    "5.1".to_string(),
                    "7.0".to_string(),
                    "7.1".to_string(),
                ],
                &settings.player.audio_output_channels,
                |s, v| s.player.audio_output_channels = v,
            ));
            body.append(&int_row(
                core,
                &t("مزج القناة الوسطى (dB)"),
                settings.player.center_mix_level_db,
                |s, v| s.player.center_mix_level_db = v,
            ));
            body.append(&section_label(&t("الترجمة")));
            body.append(&text_row(
                core,
                &t("ترميز الترجمة بلا ترميز"),
                &settings.player.subtitle_codepage,
                |s, v| s.player.subtitle_codepage = v,
            ));
            body.append(&section_label(&t("الصورة")));
            body.append(&int_row(
                core,
                &t("تقليل التشويش"),
                settings.player.picture.denoise,
                |s, v| s.player.picture.denoise = v,
            ));
            body.append(&int_row(
                core,
                &t("إزالة الغبش"),
                settings.player.picture.deblur,
                |s, v| s.player.picture.deblur = v,
            ));
            body.append(&int_row(
                core,
                &t("السطوع"),
                settings.player.picture.brightness,
                |s, v| s.player.picture.brightness = v,
            ));
            body.append(&int_row(
                core,
                &t("التباين"),
                settings.player.picture.contrast,
                |s, v| s.player.picture.contrast = v,
            ));
            body.append(&int_row(
                core,
                &t("الإشباع"),
                settings.player.picture.saturation,
                |s, v| s.player.picture.saturation = v,
            ));
            body.append(&section_label(&t("المخزن المؤقت")));
            body.append(&bool_row(
                core,
                &t("المخزن المؤقت للتشغيل"),
                settings.player.buffer_enabled,
                |s, v| s.player.buffer_enabled = v,
            ));
            body.append(&int_row(
                core,
                &t("أدنى مخزن (ms)"),
                settings.player.min_buffer_ms,
                |s, v| s.player.min_buffer_ms = v,
            ));
            body.append(&int_row(
                core,
                &t("أقصى مخزن (ms)"),
                settings.player.max_buffer_ms,
                |s, v| s.player.max_buffer_ms = v,
            ));
            body.append(&int_row(
                core,
                &t("مخزن التشغيل (ms)"),
                settings.player.buffer_for_playback_ms,
                |s, v| s.player.buffer_for_playback_ms = v,
            ));
            body.append(&int_row(
                core,
                &t("مخزن ما بعد الانقطاع (ms)"),
                settings.player.buffer_for_playback_after_rebuffer_ms,
                |s, v| s.player.buffer_for_playback_after_rebuffer_ms = v,
            ));
            body.append(&int_row(
                core,
                &t("مخزن خلفي (ms)"),
                settings.player.back_buffer_duration_ms,
                |s, v| s.player.back_buffer_duration_ms = v,
            ));
            body.append(&int_row(
                core,
                &t("حجم المخزن المستهدف (MB)"),
                settings.player.target_buffer_size_mb,
                |s, v| s.player.target_buffer_size_mb = v,
            ));
            body.append(&int_row(
                core,
                &t("حجم المخزن الخلفي (MB)"),
                settings.player.back_buffer_size_mb,
                |s, v| s.player.back_buffer_size_mb = v,
            ));
            body.append(&bool_row(
                core,
                &t("ذاكرة VOD المؤقتة"),
                settings.player.vod_cache_enabled,
                |s, v| s.player.vod_cache_enabled = v,
            ));
            body.append(&choice_row(
                core,
                &t("وضع حجم ذاكرة VOD"),
                &["auto", "manual"],
                &[t("تلقائي"), t("يدوي")],
                &settings.player.vod_cache_size_mode,
                |s, v| s.player.vod_cache_size_mode = v,
            ));
            body.append(&int_row(
                core,
                &t("حجم ذاكرة VOD (MB)"),
                settings.player.vod_cache_size_mb,
                |s, v| s.player.vod_cache_size_mb = v,
            ));
        }

        // Torrent (P2P) consent and limits of the active profile.
        let p2p = settings.p2p.clone();
        let p2p_toggle = Switch::new();
        p2p_toggle.set_active(p2p.enabled);
        {
            let core = self.core.clone();
            p2p_toggle.connect_state_set(move |_, active| {
                let _ = core
                    .app_store
                    .update_profile_settings(core.active_profile(), |settings| {
                        settings.p2p.enabled = active;
                    });
                glib::Propagation::Proceed
            });
        }
        body.append(&row(&t("تفعيل التورنت (P2P)"), &p2p_toggle));

        let upload = Switch::new();
        upload.set_active(p2p.enable_upload);
        {
            let core = self.core.clone();
            upload.connect_state_set(move |_, active| {
                let _ = core
                    .app_store
                    .update_profile_settings(core.active_profile(), |settings| {
                        settings.p2p.enable_upload = active;
                    });
                glib::Propagation::Proceed
            });
        }
        body.append(&row(&t("السماح بالرفع للآخرين"), &upload));

        let cache_names = [t("بدون"), t("2 GB"), t("5 GB"), t("10 GB")];
        let cache_values = ["NONE", "GB_2", "GB_5", "GB_10"];
        let cache_current = cache_values
            .iter()
            .position(|value| *value == p2p.cache_size)
            .unwrap_or(1);
        let cache_refs: Vec<&str> = cache_names.iter().map(|s| s.as_str()).collect();
        let cache = DropDown::from_strings(&cache_refs);
        cache.set_selected(cache_current as u32);
        {
            let core = self.core.clone();
            cache.connect_selected_notify(move |drop| {
                let value = cache_values[drop.selected() as usize].to_string();
                let _ = core
                    .app_store
                    .update_profile_settings(core.active_profile(), |settings| {
                        settings.p2p.cache_size = value;
                    });
            });
        }
        body.append(&row(&t("حد كاش التورنت"), &cache));

        // IntroDB key (used by "إرسال توقيت" in the player).
        let credentials = self
            .core
            .app_store
            .provider_credentials()
            .ok()
            .and_then(|all| all.get(&self.core.active_profile()).cloned())
            .unwrap_or_default();
        let intro_key = Entry::new();
        intro_key.set_placeholder_text(Some(&t("مفتاح IntroDB (اختياري)")));
        intro_key.set_visibility(false);
        intro_key.set_text(credentials.get("introdb").map(String::as_str).unwrap_or(""));
        let save_key = Button::with_label(&t("حفظ"));
        save_key.add_css_class("secondary");
        let key_row = GtkBox::new(Orientation::Horizontal, 8);
        key_row.set_direction(crate::gtk_ui::i18n::text_direction());
        key_row.append(&save_key);
        key_row.append(&intro_key);
        body.append(&key_row);
        {
            let core = self.core.clone();
            let intro_key = intro_key.clone();
            save_key.connect_clicked(move |_| {
                let profile = core.active_profile();
                let mut owned = core
                    .app_store
                    .provider_credentials()
                    .ok()
                    .and_then(|mut all| all.remove(&profile))
                    .unwrap_or_default();
                let key = intro_key.text().trim().to_string();
                if key.is_empty() {
                    owned.remove("introdb");
                } else {
                    owned.insert("introdb".into(), key);
                }
                let _ = core.app_store.set_provider_credentials(profile, owned);
            });
        }

        let note = Label::new(Some(&t(
            "التورنت يتطلب موافقة: عند تفعيله تستخدم مصادر التورنت محرك libtorrent المحلي. تُطبَّق خيارات هذه الصفحة على الجلسة التالية.",
        )));
        note.add_css_class("muted");
        note.set_xalign(crate::gtk_ui::i18n::start_align());
        note.set_halign(Align::Fill);
        body.append(&note);
        page
    }

    /// The original Nuvio keeps the plugin state in a Java `.properties` file. Port it once when
    /// this computer's NextGen store has no scrapers yet.
    fn import_legacy_plugins(&self) {
        let profile = self.core.active_profile();
        let view = self.core.plugins.view(profile);
        if !view.scrapers.is_empty() || !view.repositories.is_empty() {
            return;
        }
        let Some(dir) = nuvio_store::default_legacy_data_dir().ok() else {
            return;
        };
        let text = match std::fs::read_to_string(dir.join("nuvio_plugins.properties")) {
            Ok(text) => text,
            Err(_) => return,
        };
        let key = format!("plugins_state_{profile}");
        let mut state: Option<serde_json::Value> = None;
        for line in text.lines() {
            let Some((name, value)) = line.split_once('=') else {
                continue;
            };
            if name.trim() != key {
                continue;
            }
            // Java properties escape ':' and '=' inside values.
            let value = value.replace("\\:", ":").replace("\\=", "=");
            state = serde_json::from_str(&value).ok();
            break;
        }
        let Some(mut state) = state else { return };
        // The original stores `code: null` for scrapers whose source is fetched on demand;
        // `PluginScraper.code` is a plain String, so normalize null to an empty string.
        if let Some(scrapers) = state
            .get_mut("scrapers")
            .and_then(serde_json::Value::as_array_mut)
        {
            for scraper in scrapers.iter_mut() {
                if scraper.get("code").is_some_and(serde_json::Value::is_null) {
                    scraper["code"] = serde_json::Value::String(String::new());
                }
            }
        }
        eprintln!(
            "[gtk4] legacy plugins: repos={} scrapers={}",
            state
                .get("repositories")
                .and_then(|v| v.as_array())
                .map(Vec::len)
                .unwrap_or(0),
            state
                .get("scrapers")
                .and_then(|v| v.as_array())
                .map(Vec::len)
                .unwrap_or(0)
        );
        let mut all: serde_json::Value = self
            .core
            .app_store
            .read("plugins")
            .ok()
            .flatten()
            .unwrap_or_else(|| serde_json::Value::Object(Default::default()));
        all[profile.to_string()] = state;
        if let Err(error) = self.core.app_store.write("plugins", &all) {
            eprintln!("[gtk4] legacy plugins write failed: {error}");
        }
        let raw: Option<serde_json::Value> = self.core.app_store.read("plugins").ok().flatten();
        eprintln!(
            "[gtk4] plugins raw scrapers={:?} keys={:?}",
            raw.as_ref()
                .and_then(|value| value.get(profile.to_string()))
                .and_then(|value| value.get("scrapers"))
                .and_then(|value| value.as_array())
                .map(Vec::len),
            raw.as_ref()
                .and_then(|value| value.as_object())
                .map(|map| map.keys().cloned().collect::<Vec<_>>())
        );
        let check = self.core.plugins.view(profile);
        eprintln!(
            "[gtk4] plugins after import: repos={} scrapers={}",
            check.repositories.len(),
            check.scrapers.len()
        );
    }

    fn plugins_page(self: &Rc<Self>) -> GtkBox {
        self.import_legacy_plugins();
        let (page, body) = self.page(tr(self.lang, "plugins"));
        plugins_manager::build(self.core.clone(), body);
        page
    }

    fn servers_page(self: &Rc<Self>) -> GtkBox {
        let (page, body) = self.page(tr(self.lang, "servers"));
        let list = GtkBox::new(Orientation::Vertical, 6);
        list.set_direction(crate::gtk_ui::i18n::text_direction());
        body.append(&list);

        let form = GtkBox::new(Orientation::Vertical, 8);
        form.set_direction(crate::gtk_ui::i18n::text_direction());
        let providers = ["jellyfin", "emby", "plex", "silo"];
        let provider = DropDown::from_strings(&providers);
        let address = Entry::new();
        address.set_placeholder_text(Some("http://192.168.1.10:8096"));
        let user = Entry::new();
        user.set_placeholder_text(Some(&t("اسم المستخدم")));
        let password = Entry::new();
        password.set_placeholder_text(Some(&t("كلمة المرور")));
        password.set_visibility(false);
        let connect = Button::with_label(&t("اتصال"));
        connect.add_css_class("primary");
        let status = Label::new(None);
        status.add_css_class("muted");
        status.set_xalign(crate::gtk_ui::i18n::start_align());
        status.set_halign(Align::Fill);
        status.set_wrap(true);
        form.append(&provider);
        form.append(&address);
        form.append(&user);
        form.append(&password);
        form.append(&connect);
        form.append(&status);
        body.append(&form);

        let screen = self.clone();
        let list_arc = list.clone();
        let reload: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
        let slot = reload.clone();
        let rows_slot = slot.clone();
        let reload_fn = Rc::new(move || {
            while let Some(child) = list_arc.first_child() {
                list_arc.remove(&child);
            }
            let profile = screen.core.active_profile();
            let connections =
                nuvio_app::services::servers::connections(&screen.core.app_store, profile)
                    .unwrap_or_default();
            if connections.is_empty() {
                let empty = Label::new(Some(&t("لا سيرفرات متصلة.")));
                empty.add_css_class("muted");
                empty.set_xalign(crate::gtk_ui::i18n::start_align());
                empty.set_halign(Align::Fill);
                list_arc.append(&empty);
                return;
            }
            for connection in connections {
                let row = GtkBox::new(Orientation::Horizontal, 10);
                row.set_direction(crate::gtk_ui::i18n::text_direction());
                row.add_css_class("episode-row");
                let label = Label::new(Some(&format!(
                    "{} — {} ({})",
                    connection.name, connection.address, connection.provider
                )));
                label.set_xalign(crate::gtk_ui::i18n::start_align());
                label.set_halign(Align::Fill);
                label.set_hexpand(true);
                label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                let browse = Button::with_label(&t("تصفح"));
                browse.add_css_class("secondary");
                {
                    let target = screen.clone();
                    let id = connection.id.clone();
                    let name = connection.name.clone();
                    browse.connect_clicked(move |_| {
                        (target.on_browse_server)(id.clone(), name.clone());
                    });
                }
                let remove = Button::with_label(&t("حذف"));
                remove.add_css_class("secondary");
                {
                    let core = screen.core.clone();
                    let id = connection.id.clone();
                    let slot = rows_slot.clone();
                    remove.connect_clicked(move |_| {
                        let _ = nuvio_app::services::servers::remove(
                            &core.app_store,
                            core.active_profile(),
                            &id,
                        );
                        if let Some(reload) = slot.borrow().as_ref() {
                            reload();
                        }
                    });
                }
                row.append(&browse);
                row.append(&remove);
                row.append(&label);
                list_arc.append(&row);
            }
        });
        *reload.borrow_mut() = Some(reload_fn.clone());
        reload_fn();

        {
            let screen = self.clone();
            let slot = slot.clone();
            let provider = provider.clone();
            let address = address.clone();
            let user = user.clone();
            let password = password.clone();
            let status = status.clone();
            connect.connect_clicked(move |_| {
                let provider_name = providers[provider.selected() as usize].to_string();
                let address_value = address.text().trim().to_string();
                if address_value.is_empty() {
                    status.set_text(&t("أدخل عنوان السيرفر."));
                    return;
                }
                let user_value = user.text().to_string();
                let password_value = password.text().to_string();
                status.set_text(&t("جارٍ الاتصال…"));
                let core = screen.core.clone();
                let status_done = status.clone();
                let slot = slot.clone();
                run_blocking(
                    "nuvio-server-add",
                    move || {
                        core.runtime.block_on(nuvio_app::services::servers::add(
                            &core.app_store,
                            core.active_profile(),
                            &provider_name,
                            &address_value,
                            &user_value,
                            &password_value,
                        ))
                    },
                    move |result| match result {
                        Ok(connection) => {
                            status_done.set_text(&crate::gtk_ui::i18n::t_fmt(
                                "تم الاتصال: {}",
                                &[format!("{}", connection.name)],
                            ));
                            if let Some(reload) = slot.borrow().as_ref() {
                                reload();
                            }
                        }
                        Err(error) => status_done.set_text(&crate::gtk_ui::i18n::t_fmt(
                            "تعذّر الاتصال: {}",
                            &[format!("{}", error)],
                        )),
                    },
                );
            });
        }
        page
    }

    fn fonts_page(self: &Rc<Self>) -> GtkBox {
        let (page, body) = self.page(tr(self.lang, "fonts"));
        let settings = self
            .core
            .app_store
            .profile_settings(self.core.active_profile())
            .unwrap_or_default();
        let list = nuvio_app::services::fonts::list(&self.core.app_store);
        let mut names = vec![t("الافتراضي")];
        let mut values: Vec<String> = vec![String::new()];
        for font in &list.imported {
            names.push(font.name.clone());
            values.push(font.id.clone());
        }
        for family in list.system.iter().take(40) {
            names.push(family.clone());
            values.push(format!("system:{family}"));
        }
        let current = values
            .iter()
            .position(|value| *value == settings.player.subtitle.font_id)
            .unwrap_or(0);
        let names_ref: Vec<&str> = names.iter().map(String::as_str).collect();
        let choice = DropDown::from_strings(&names_ref);
        choice.set_selected(current as u32);
        {
            let core = self.core.clone();
            choice.connect_selected_notify(move |drop| {
                let value = values[drop.selected() as usize].clone();
                let _ = core
                    .app_store
                    .update_profile_settings(core.active_profile(), |settings| {
                        settings.player.subtitle.font_id = value;
                    });
            });
        }
        body.append(&row(&t("خط الترجمة"), &choice));

        let import = Button::with_label(&t("استيراد خط (TTF/OTF)"));
        import.add_css_class("secondary");
        let status = Label::new(None);
        status.add_css_class("muted");
        status.set_xalign(crate::gtk_ui::i18n::start_align());
        status.set_halign(Align::Fill);
        {
            let core = self.core.clone();
            let status_done = status.clone();
            let root = self.root.clone();
            import.connect_clicked(move |_| {
                let Some(window) = root
                    .root()
                    .and_then(|root| root.downcast::<gtk4::Window>().ok())
                else {
                    return;
                };
                let dialog = gtk4::FileDialog::new();
                let core = core.clone();
                let status_done = status_done.clone();
                dialog.open(
                    Some(&window),
                    None::<&gtk4::gio::Cancellable>,
                    move |result| {
                        let Ok(file) = result else { return };
                        let Some(path) = file.path() else { return };
                        match nuvio_app::services::fonts::import(&core.app_store, &path) {
                            Ok(font) => {
                                status_done.set_text(&crate::gtk_ui::i18n::t_fmt(
                                    "تم استيراد «{}». أعد فتح الصفحة لاختياره.",
                                    &[format!("{}", font.name)],
                                ));
                            }
                            Err(error) => status_done.set_text(&crate::gtk_ui::i18n::t_fmt(
                                "تعذّر الاستيراد: {}",
                                &[format!("{}", error)],
                            )),
                        }
                    },
                );
            });
        }
        body.append(&import);
        body.append(&status);
        page
    }

    fn updates_page(self: &Rc<Self>) -> GtkBox {
        let (page, body) = self.page(tr(self.lang, "updates"));
        let version = env!("CARGO_PKG_VERSION");
        let repository = std::env::var("NUVIO_UPDATE_REPOSITORY").ok();
        for line in [
            crate::gtk_ui::i18n::t_fmt("الإصدار الحالي: {}", &[format!("{}", version)]),
            crate::gtk_ui::i18n::t_fmt(
                "مستودع التحديثات: {}",
                &[format!(
                    "{}",
                    repository
                        .clone()
                        .unwrap_or_else(|| t("غير مهيأ لهذه النسخة"))
                )],
            ),
        ] {
            let label = Label::new(Some(&line));
            label.set_xalign(crate::gtk_ui::i18n::start_align());
            label.set_halign(Align::Fill);
            label.set_selectable(true);
            body.append(&label);
        }
        let check = Button::with_label(&t("التحقق من آخر إصدار"));
        check.add_css_class("primary");
        let status = Label::new(None);
        status.add_css_class("muted");
        status.set_xalign(crate::gtk_ui::i18n::start_align());
        status.set_halign(Align::Fill);
        status.set_wrap(true);
        status.set_selectable(true);
        {
            let core = self.core.clone();
            let status_done = status.clone();
            let repository = repository.clone();
            check.connect_clicked(move |_| {
                let Some(repository) = repository.clone() else {
                    status_done.set_text(&t("لا يوجد مستودع تحديثات مهيأ."));
                    return;
                };
                status_done.set_text(&t("جارٍ التحقق…"));
                let core = core.clone();
                let status_done = status_done.clone();
                run_blocking(
                    "nuvio-update-check",
                    move || {
                        core.runtime.block_on(core.client.get_text(
                            &format!("https://api.github.com/repos/{repository}/releases/latest"),
                            true,
                        ))
                    },
                    move |result| match result {
                        Ok(payload) => {
                            let tag = serde_json::from_str::<serde_json::Value>(&payload)
                                .ok()
                                .and_then(|value| {
                                    value
                                        .get("tag_name")
                                        .and_then(|tag| tag.as_str())
                                        .map(str::to_string)
                                });
                            match tag {
                                Some(tag) if tag.trim_start_matches('v') != version => {
                                    status_done.set_text(&crate::gtk_ui::i18n::t_fmt(
                                        "يتوفر إصدار أحدث: {}",
                                        &[format!("{}", tag)],
                                    ));
                                }
                                Some(_) => status_done.set_text(&t("أنت على آخر إصدار.")),
                                None => status_done.set_text(&t("لم أفهم رد GitHub.")),
                            }
                        }
                        Err(error) => status_done.set_text(&crate::gtk_ui::i18n::t_fmt(
                            "تعذّر التحقق: {}",
                            &[format!("{}", error)],
                        )),
                    },
                );
            });
        }
        body.append(&check);
        body.append(&status);
        page
    }

    /// Settings → Network: encrypted DNS provider, applied app-wide (including Knaben's lookups).
    fn network_page(self: &Rc<Self>) -> GtkBox {
        let (page, body) = self.page(tr(self.lang, "network"));
        let saved = network::settings(&self.core.app_store);
        let card = GtkBox::new(Orientation::Vertical, 12);
        card.set_direction(crate::gtk_ui::i18n::text_direction());
        card.add_css_class("settings-card");
        body.append(&card);

        let title = Label::new(Some(&t("DNS المشفّر")));
        title.add_css_class("row-title");
        title.set_xalign(crate::gtk_ui::i18n::start_align());
        title.set_halign(Align::Fill);
        card.append(&title);

        let intro = Label::new(Some(&t(
            "ابحث عن المواقع التي يستخدمها التطبيق عبر HTTPS مع الخدمة التي تختارها بدل DNS الشبكة. يتجاوز حجب DNS ويحافظ على خصوصية الاستعلامات. بإيقافه: يُستخدم DNS الشبكة.",
        )));
        intro.add_css_class("muted");
        intro.set_wrap(true);
        intro.set_max_width_chars(90);
        intro.set_xalign(crate::gtk_ui::i18n::start_align());
        intro.set_halign(Align::Fill);
        card.append(&intro);

        let choices = [
            ("off", "Off"),
            ("cloudflare", "Cloudflare 1.1.1.1"),
            ("google", "Google 8.8.8.8"),
            ("quad9", "Quad9 9.9.9.9"),
            ("custom", "Custom..."),
        ];
        let chips = GtkBox::new(Orientation::Horizontal, 6);
        chips.set_direction(gtk4::TextDirection::Ltr);
        card.append(&chips);
        let buttons: Rc<RefCell<Vec<(String, Button)>>> = Rc::new(RefCell::new(Vec::new()));
        let status = Label::new(None);
        status.add_css_class("muted");
        status.set_wrap(true);
        status.set_xalign(crate::gtk_ui::i18n::start_align());
        status.set_halign(Align::Fill);

        let custom = Entry::new();
        custom.set_placeholder_text(Some("https://dns.example.com/dns-query"));
        custom.set_text(&saved.custom_url);
        custom.set_hexpand(true);
        let save = Button::with_label(&t("حفظ"));
        save.add_css_class("secondary");
        let custom_box = GtkBox::new(Orientation::Horizontal, 8);
        custom_box.set_direction(crate::gtk_ui::i18n::text_direction());
        let custom_label = Label::new(Some(&t("رابط DNS مخصص")));
        custom_label.set_xalign(crate::gtk_ui::i18n::start_align());
        custom_label.set_halign(Align::Fill);
        custom_label.set_hexpand(true);
        custom_box.append(&save);
        custom_box.append(&custom);
        custom_box.append(&custom_label);
        card.append(&custom_box);

        let active_mode = Rc::new(RefCell::new(saved.mode.clone()));
        for (mode, label) in choices {
            let button = Button::with_label(label);
            button.add_css_class("chip");
            if saved.mode == mode {
                button.add_css_class("active");
            }
            let core = self.core.clone();
            let closure_buttons = buttons.clone();
            let status = status.clone();
            let custom = custom.clone();
            let active_mode = active_mode.clone();
            let mode = mode.to_string();
            let closure_mode = mode.clone();
            button.connect_clicked(move |_| {
                let config = DnsConfig {
                    mode: closure_mode.clone(),
                    custom_url: custom.text().to_string(),
                };
                match network::set(&core.app_store, config) {
                    Ok(()) => {
                        *active_mode.borrow_mut() = closure_mode.clone();
                        for (other, button) in closure_buttons.borrow().iter() {
                            if other == &closure_mode {
                                button.add_css_class("active");
                            } else {
                                button.remove_css_class("active");
                            }
                        }
                        custom.set_sensitive(closure_mode == "custom");
                        status.set_text(&t("✓ تم الحفظ. يُطبّق على الطلبات الجديدة فورًا."));
                    }
                    Err(error) => status.set_text(&crate::gtk_ui::i18n::t_fmt(
                        "تعذّر الحفظ: {}",
                        &[format!("{}", error)],
                    )),
                }
            });
            chips.append(&button);
            buttons.borrow_mut().push((mode, button));
        }
        custom.set_sensitive(saved.mode == "custom");

        {
            let core = self.core.clone();
            let custom = custom.clone();
            let status = status.clone();
            let active_mode = active_mode.clone();
            save.connect_clicked(move |_| {
                let mode = active_mode.borrow().clone();
                if mode == "custom" && !network::valid_custom_url(&custom.text()) {
                    status.set_text(&t("أدخل رابط DNS JSON يبدأ بـ https:// ويحوي اسم مضيف."));
                    return;
                }
                let config = DnsConfig {
                    mode,
                    custom_url: custom.text().to_string(),
                };
                match network::set(&core.app_store, config) {
                    Ok(()) => status.set_text(&t("✓ تم الحفظ.")),
                    Err(error) => status.set_text(&crate::gtk_ui::i18n::t_fmt(
                        "تعذّر الحفظ: {}",
                        &[format!("{}", error)],
                    )),
                }
            });
        }
        card.append(&status);
        let note = Label::new(Some(&t(
            "يشمل هذا طلبات التطبيق (الإضافات، المصادر، الترجمة، الحساب، الديبرد، Knaben) والروابط التي يمررها للمشغّل. لا يشمل ملفات الفيديو المفتوحة مباشرة من مضيفها ولا تنزيلات التورنت؛ استخدم إعدادات DNS في النظام لتلك. التغيير يُطبّق على الطلبات الجديدة فورًا، وبشكل كامل بعد إعادة تشغيل التطبيق.",
        )));
        note.add_css_class("muted");
        note.set_wrap(true);
        note.set_max_width_chars(95);
        note.set_xalign(crate::gtk_ui::i18n::start_align());
        note.set_halign(Align::Fill);
        card.append(&note);
        page
    }

    fn continue_watching_page(self: &Rc<Self>) -> GtkBox {
        let (page, body) = self.page(tr(self.lang, "continuewatching"));
        let settings = self
            .core
            .app_store
            .profile_settings(self.core.active_profile())
            .unwrap_or_default();
        let cw = &settings.continue_watching;
        let core = &self.core;
        body.append(&section_label(&t("الظهور")));
        body.append(&bool_row(
            core,
            &t("إظهار شريط المتابعة"),
            cw.visible,
            |s, v| s.continue_watching.visible = v,
        ));
        body.append(&choice_row(
            core,
            &t("أسلوب بطاقة المتابعة"),
            &["card", "wide", "poster"],
            &[t("بطاقة"), t("عريض"), t("بوستر")],
            &cw.style,
            |s, v| s.continue_watching.style = v,
        ));
        body.append(&section_label(&t("سلوك الحلقة التالية")));
        body.append(&bool_row(
            core,
            &t("استخدام صور الحلقات"),
            cw.use_episode_thumbnails,
            |s, v| s.continue_watching.use_episode_thumbnails = v,
        ));
        body.append(&bool_row(
            core,
            &t("من أبعد حلقة شوهدت"),
            cw.up_next_from_furthest_episode,
            |s, v| s.continue_watching.up_next_from_furthest_episode = v,
        ));
        body.append(&bool_row(
            core,
            &t("إظهار الحلقات القادمة غير المعروضة"),
            cw.show_unaired_next_up,
            |s, v| s.continue_watching.show_unaired_next_up = v,
        ));
        body.append(&bool_row(
            core,
            &t("تمويه الحلقة التالية"),
            cw.blur_next_up,
            |s, v| s.continue_watching.blur_next_up = v,
        ));
        body.append(&bool_row(
            core,
            &t("اقتراح الاستئناف عند الإطلاق"),
            cw.show_resume_prompt_on_launch,
            |s, v| s.continue_watching.show_resume_prompt_on_launch = v,
        ));
        body.append(&choice_row(
            core,
            &t("ترتيب المتابعة"),
            &["default", "streaming", "splitUpcoming"],
            &[t("افتراضي"), t("حسب البث"), t("منفصل للقادم")],
            &cw.sort_mode,
            |s, v| s.continue_watching.sort_mode = v,
        ));
        body.append(&choice_row(
            core,
            &t("إجراء النقر"),
            &["stream", "details", "detailsForUpcoming"],
            &[t("تشغيل"), t("التفاصيل"), t("التفاصيل للقادم")],
            &cw.click_action,
            |s, v| s.continue_watching.click_action = v,
        ));
        page
    }

    fn streams_settings_page(self: &Rc<Self>) -> GtkBox {
        let (page, body) = self.page(tr(self.lang, "streams"));
        let settings = self
            .core
            .app_store
            .profile_settings(self.core.active_profile())
            .unwrap_or_default();
        let core = &self.core;
        body.append(&bool_row(
            core,
            &t("إعادة استخدام آخر رابط"),
            settings.player.reuse_last_link_enabled,
            |s, v| s.player.reuse_last_link_enabled = v,
        ));
        body.append(&int_row(
            core,
            &t("مدة الاحتفاظ بالرابط (ساعات)"),
            settings.player.reuse_last_link_cache_hours,
            |s, v| s.player.reuse_last_link_cache_hours = v,
        ));
        body.append(&choice_row(
            core,
            &t("وضع التشغيل التلقائي"),
            &["manual", "firstStream", "regexMatch"],
            &[t("يدوي"), t("أول مصدر"), t("مطابقة نمط")],
            &settings.player.auto_play_mode,
            |s, v| s.player.auto_play_mode = v,
        ));
        body.append(&choice_row(
            core,
            &t("مصادر التشغيل التلقائي"),
            &["allSources", "installedAddonsOnly", "enabledPluginsOnly"],
            &[
                t("كل المصادر"),
                t("الإضافات المثبتة فقط"),
                t("السكريبتات فقط"),
            ],
            &settings.player.auto_play_source,
            |s, v| s.player.auto_play_source = v,
        ));
        body.append(&text_row(
            core,
            &t("نمط مطابقة المصدر"),
            &settings.player.auto_play_regex,
            |s, v| s.player.auto_play_regex = v,
        ));
        body.append(&int_row(
            core,
            &t("مهلة التشغيل التلقائي (ثوانٍ)"),
            settings.player.auto_play_timeout_seconds,
            |s, v| s.player.auto_play_timeout_seconds = v,
        ));
        body.append(&section_label(&t("الرجوع عند الفشل")));
        body.append(&bool_row(
            core,
            &t("تجربة المصدر التالي عند الفشل"),
            settings.player.auto_play_fallback_on_failure,
            |s, v| s.player.auto_play_fallback_on_failure = v,
        ));
        body.append(&int_row(
            core,
            &t("أقصى عدد مصادر للتجربة"),
            settings.player.auto_play_fallback_max_sources,
            |s, v| s.player.auto_play_fallback_max_sources = v,
        ));
        body.append(&int_row(
            core,
            &t("مهلة بدء التشغيل (ثوانٍ)"),
            settings.player.auto_play_fallback_startup_timeout_seconds,
            |s, v| s.player.auto_play_fallback_startup_timeout_seconds = v,
        ));
        page
    }

    fn licenses_page(self: &Rc<Self>) -> GtkBox {
        let (page, body) = self.page(tr(self.lang, "licenses"));
        for line in [
            "Nuvio GTK4 — GPL-3.0-only.",
            "libmpv — GPL-2.0-or-later (runtime).",
            "Nuvio Engine (libtorrent) — BSD-3-Clause.",
            "nuvio-usenet engine — GPL-3.0 (NuvioMedia/nuvio-usenet-engine); see its NOTICE.md and licenses/.",
            "Knaben — knaben.org search index; torrent metadata only.",
            "Easynews — the user's own subscription; searches run from this device.",
            "This product uses the TMDB API but is not endorsed or certified by TMDB.",
        ] {
            let label = Label::new(Some(line));
            label.set_xalign(crate::gtk_ui::i18n::start_align());
            label.set_halign(Align::Fill);
            label.set_wrap(true);
            label.set_selectable(true);
            body.append(&label);
        }
        page
    }

    fn about_page(self: &Rc<Self>) -> GtkBox {
        let (page, body) = self.page(tr(self.lang, "about"));
        for line in [
            t("Nuvio GTK4 — عميل GTK4 أصلي (Linux)."),
            t("المشغل: libmpv عبر mpv_render_context (Wayland/X11) بدون GTK3 أو WebKit."),
            t("الواجهة: GTK 4، واجهة عربية RTL، تصميم مستوحى من نسخة الويب."),
            t("الترخيص: GPL-3.0-only."),
        ] {
            let label = Label::new(Some(&line));
            label.set_xalign(crate::gtk_ui::i18n::start_align());
            label.set_halign(Align::Fill);
            label.set_wrap(true);
            label.set_max_width_chars(80);
            body.append(&label);
        }
        page
    }
}

fn section_label(text: &str) -> Label {
    let label = Label::new(Some(text));
    label.add_css_class("settings-subhead");
    label.set_xalign(crate::gtk_ui::i18n::start_align());
    label.set_halign(Align::Fill);
    label
}

fn bool_row(
    core: &Arc<AppCore>,
    label: &str,
    initial: bool,
    apply: fn(&mut ProfileSettings, bool),
) -> GtkBox {
    let switch = Switch::new();
    switch.set_active(initial);
    let core = core.clone();
    switch.connect_state_set(move |_, active| {
        let _ = core
            .app_store
            .update_profile_settings(core.active_profile(), |settings| apply(settings, active));
        glib::Propagation::Proceed
    });
    row(label, &switch)
}

fn int_row(
    core: &Arc<AppCore>,
    label: &str,
    initial: i64,
    apply: fn(&mut ProfileSettings, i64),
) -> GtkBox {
    let entry = Entry::new();
    entry.set_text(&initial.to_string());
    entry.set_width_chars(10);
    let core = core.clone();
    entry.connect_activate(move |entry| {
        if let Ok(value) = entry.text().trim().parse::<i64>() {
            let _ = core
                .app_store
                .update_profile_settings(core.active_profile(), |settings| apply(settings, value));
        }
    });
    row(label, &entry)
}

fn float_row(
    core: &Arc<AppCore>,
    label: &str,
    initial: f64,
    apply: fn(&mut ProfileSettings, f64),
) -> GtkBox {
    let entry = Entry::new();
    entry.set_text(&format!("{initial}"));
    entry.set_width_chars(10);
    let core = core.clone();
    entry.connect_activate(move |entry| {
        if let Ok(value) = entry.text().trim().parse::<f64>() {
            let _ = core
                .app_store
                .update_profile_settings(core.active_profile(), |settings| apply(settings, value));
        }
    });
    row(label, &entry)
}

fn text_row(
    core: &Arc<AppCore>,
    label: &str,
    initial: &str,
    apply: fn(&mut ProfileSettings, String),
) -> GtkBox {
    let entry = Entry::new();
    entry.set_text(initial);
    entry.set_hexpand(true);
    let core = core.clone();
    entry.connect_activate(move |entry| {
        let value = entry.text().trim().to_string();
        let _ = core
            .app_store
            .update_profile_settings(core.active_profile(), |settings| apply(settings, value));
    });
    row(label, &entry)
}

fn choice_row(
    core: &Arc<AppCore>,
    label: &str,
    values: &'static [&'static str],
    labels: &[String],
    current: &str,
    apply: fn(&mut ProfileSettings, String),
) -> GtkBox {
    let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    let drop = DropDown::from_strings(&refs);
    let selected = values
        .iter()
        .position(|value| *value == current)
        .unwrap_or(0);
    drop.set_selected(selected as u32);
    let core = core.clone();
    drop.connect_selected_notify(move |drop| {
        let value = values[drop.selected() as usize].to_string();
        let _ = core
            .app_store
            .update_profile_settings(core.active_profile(), |settings| apply(settings, value));
    });
    row(label, &drop)
}

fn row(label: &str, control: &impl IsA<gtk4::Widget>) -> GtkBox {
    let row = GtkBox::new(Orientation::Horizontal, 10);
    row.set_direction(crate::gtk_ui::i18n::text_direction());
    let name = Label::new(Some(label));
    name.set_xalign(crate::gtk_ui::i18n::start_align());
    name.set_halign(Align::Fill);
    name.set_hexpand(true);
    row.append(&name);
    row.append(control);
    row
}
