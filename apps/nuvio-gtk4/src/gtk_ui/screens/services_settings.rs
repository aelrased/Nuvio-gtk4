//! Settings → Services: Trakt / Simkl / MDBList device flows, tracking sources, Discord
//! presence, MDBList ratings and Debrid keys. Ported from the original's
//! `TrackingCredentialsPanel` + `Settings.tsx` services page; all service calls live in
//! `nuvio-app`, so tokens and device codes never appear in the UI.

use crate::gtk_ui::i18n::t;
use crate::gtk_ui::util::run_blocking;
use gdk4::prelude::*;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, DropDown, Entry, Label, Orientation, Switch,
};
use nuvio_app::services::{debrid, discord, mdblist, simkl, tracking};
use nuvio_store::tracking::TrackingToken;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

/// OAuth client ids may be baked in at build time (the original reads them from
/// `local.properties`). User-entered values in the local store take precedence.
fn tracking_default(key: &str) -> Option<&'static str> {
    match key {
        "trakt:clientId" => option_env!("NUVIO_TRAKT_CLIENT_ID"),
        "trakt:clientSecret" => option_env!("NUVIO_TRAKT_CLIENT_SECRET"),
        "simkl:clientId" => option_env!("NUVIO_SIMKL_CLIENT_ID"),
        "mdblist:clientId" => option_env!("NUVIO_MDBLIST_CLIENT_ID"),
        _ => None,
    }
    .filter(|value| !value.is_empty())
}

pub fn tracking_value(core: &Arc<nuvio_app::AppCore>, key: &str) -> Option<String> {
    core.app_store
        .tracking_credentials(core.active_profile())
        .ok()
        .and_then(|map| map.get(key).cloned())
        .filter(|value| !value.is_empty())
        .or_else(|| tracking_default(key).map(str::to_string))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Provider {
    Trakt,
    Simkl,
    Mdblist,
}

impl Provider {
    fn id(self) -> &'static str {
        match self {
            Self::Trakt => "trakt",
            Self::Simkl => "simkl",
            Self::Mdblist => "mdblist",
        }
    }
    fn client_key(self) -> &'static str {
        match self {
            Self::Trakt => "trakt:clientId",
            Self::Simkl => "simkl:clientId",
            Self::Mdblist => "mdblist:clientId",
        }
    }
    fn secret_key(self) -> Option<&'static str> {
        match self {
            Self::Trakt => Some("trakt:clientSecret"),
            _ => None,
        }
    }
    fn title(self) -> &'static str {
        match self {
            Self::Trakt => "Trakt",
            Self::Simkl => "Simkl",
            Self::Mdblist => "MDBList",
        }
    }
    fn description(self) -> String {
        match self {
            Self::Trakt => t("زامن قائمتك وتقدّم المشاهدة و«متابعة المشاهدة» مع Trakt."),
            Self::Simkl => t("زامن القوائم والسجل والتقدّم مع Simkl."),
            Self::Mdblist => t("زامن السجل والتقدّم بين الأجهزة عبر MDBList."),
        }
    }
    fn developer_url(self) -> &'static str {
        match self {
            Self::Trakt => "https://trakt.tv/oauth/applications",
            Self::Simkl => "https://simkl.com/apps/",
            Self::Mdblist => "https://mdblist.com/developer",
        }
    }
}

#[derive(Clone)]
struct TrackingView {
    configured: bool,
    connected: bool,
    from_build: bool,
}

fn tracking_view(core: &Arc<nuvio_app::AppCore>, provider: Provider) -> TrackingView {
    let profile = core.active_profile();
    let configured = match provider {
        Provider::Trakt => {
            tracking_value(core, "trakt:clientId").is_some()
                && tracking_value(core, "trakt:clientSecret").is_some()
        }
        Provider::Simkl => tracking_value(core, "simkl:clientId").is_some(),
        Provider::Mdblist => tracking_value(core, "mdblist:clientId").is_some(),
    };
    let from_build = match provider {
        Provider::Trakt => {
            tracking_default("trakt:clientId").is_some()
                && tracking_default("trakt:clientSecret").is_some()
        }
        Provider::Simkl => tracking_default("simkl:clientId").is_some(),
        Provider::Mdblist => tracking_default("mdblist:clientId").is_some(),
    };
    let connected = tracking::connected(&core.app_store, profile, provider.id())
        || (provider == Provider::Mdblist && mdblist::view(&core.app_store, profile).api_key_set);
    TrackingView {
        configured,
        connected,
        from_build,
    }
}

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

fn open_url(root: &GtkBox, url: &str) {
    let Some(window) = root.root().and_then(|root| root.downcast::<gtk4::Window>().ok()) else {
        return;
    };
    gtk4::UriLauncher::new(url).launch(Some(&window), gtk4::gio::Cancellable::NONE, |_| {});
}

/// Result of one device-flow poll, independent of provider.
enum PollOutcome {
    Authorized,
    Pending,
    SlowDown,
    Failed(String),
}

impl From<Result<tracking::PollResult, String>> for PollOutcome {
    fn from(result: Result<tracking::PollResult, String>) -> Self {
        match result {
            Ok(tracking::PollResult::Authorized) => Self::Authorized,
            Ok(tracking::PollResult::Pending) => Self::Pending,
            Ok(tracking::PollResult::SlowDown) => Self::SlowDown,
            Ok(other) => Self::Failed(crate::gtk_ui::i18n::t_fmt("انتهت الجلسة أو فشل التفويض: {}", &[format!("{:?}", other)])),
            Err(error) => Self::Failed(error),
        }
    }
}

/// Device-flow start info of all three providers.
struct DeviceStart {
    user_code: String,
    verification_url: String,
    interval_secs: i64,
    /// Simkl's V2 device flow handles the token locally instead of the tracking store helper.
    device_code: String,
}

/// A tracking card plus a callback that refreshes it from the store.
struct TrackingCard {
    widget: GtkBox,
    rebuild: Rc<dyn Fn()>,
}

fn tracking_card(
    core: &Arc<nuvio_app::AppCore>,
    root: &GtkBox,
    provider: Provider,
    reload_all: &Rc<dyn Fn()>,
) -> TrackingCard {
    let card = GtkBox::new(Orientation::Vertical, 8);
    card.set_direction(crate::gtk_ui::i18n::text_direction());
    card.add_css_class("provider-card");
    let main = GtkBox::new(Orientation::Vertical, 8);
    main.set_direction(crate::gtk_ui::i18n::text_direction());
    let device = GtkBox::new(Orientation::Vertical, 8);
    device.set_direction(crate::gtk_ui::i18n::text_direction());
    device.set_visible(false);
    card.append(&main);
    card.append(&device);

    let timer: Rc<Cell<Option<glib::SourceId>>> = Rc::new(Cell::new(None));

    let rebuild: Rc<dyn Fn()> = {
        let core = core.clone();
        let main = main.clone();
        let device = device.clone();
        let root = root.clone();
        let reload_all = reload_all.clone();
        let timer = timer.clone();
        Rc::new(move || {
            while let Some(child) = main.first_child() {
                main.remove(&child);
            }
            main.set_visible(true);
            let view = tracking_view(&core, provider);
            main.append(&muted(&provider.description()));
            main.append(&muted(&crate::gtk_ui::i18n::t_fmt("المفتاح: {} · الحالة: {}", &[format!("{}", if view.configured { t("مهيّأ") } else { t("غير مهيّأ") }), format!("{}", if view.connected { t("متصل") } else { t("غير متصل") })])));
            main.append(&muted(&crate::gtk_ui::i18n::t_fmt("مكان إنشاء التطبيق: {}", &[format!("{}", provider.developer_url())])));

            let status = Label::new(None);
            status.set_xalign(crate::gtk_ui::i18n::start_align());
            status.set_halign(Align::Fill);
            status.set_wrap(true);
            main.append(&status);

            if view.connected {
                let actions = GtkBox::new(Orientation::Horizontal, 8);
                actions.set_direction(crate::gtk_ui::i18n::text_direction());
                if provider != Provider::Mdblist {
                    let sync = Button::with_label(&t("مزامنة المشاهدة"));
                    sync.add_css_class("primary");
                    let core = core.clone();
                    let status = status.clone();
                    sync.connect_clicked(move |_| {
                        let Some(client_id) = tracking_value(&core, provider.client_key()) else {
                            status.set_text(&t("أدخل معرّف العميل أولاً."));
                            return;
                        };
                        let core = core.clone();
                        let status = status.clone();
                        let profile = core.active_profile();
                        status.set_text(&t("جارٍ مزامنة المشاهدة…"));
                        run_blocking(
                            "nuvio-tracking-sync",
                            move || {
                                core.runtime.block_on(tracking::sync_watched(
                                    &core.app_store,
                                    profile,
                                    provider.id(),
                                    &client_id,
                                ))
                            },
                            move |result| match result {
                                Ok(report) => status.set_text(&crate::gtk_ui::i18n::t_fmt("تمت المزامنة: {} أفلام و{} حلقات.", &[format!("{}", report.movies), format!("{}", report.episodes)])),
                                Err(error) => {
                                    status.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّرت المزامنة: {}", &[format!("{}", error)]))
                                }
                            },
                        );
                    });
                    actions.append(&sync);
                }
                let disconnect = Button::with_label(&t("فصل الاتصال"));
                disconnect.add_css_class("secondary");
                {
                    let core = core.clone();
                    let reload_all = reload_all.clone();
                    disconnect.connect_clicked(move |_| {
                        let _ = tracking::disconnect(
                            &core.app_store,
                            core.active_profile(),
                            provider.id(),
                        );
                        reload_all();
                    });
                }
                actions.append(&disconnect);
                main.append(&actions);
            } else {
                let connect = Button::with_label(&crate::gtk_ui::i18n::t_fmt("الاتصال بـ {}", &[format!("{}", provider.title())]));
                connect.add_css_class("primary");
                connect.set_sensitive(view.configured);
                // Every nested `move` closure captures its own local clone so the rebuild
                // closure stays `Fn` and can be called again after a connection change.
                let connect_core = core.clone();
                let connect_main = main.clone();
                let connect_device = device.clone();
                let connect_root = root.clone();
                let connect_reload = reload_all.clone();
                let connect_timer = timer.clone();
                let connect_status = status.clone();
                connect.connect_clicked(move |_| {
                    let client_id = tracking_value(&connect_core, provider.client_key());
                    let client_secret = provider
                        .secret_key()
                        .and_then(|key| tracking_value(&connect_core, key));
                    let Some(client_id) = client_id else {
                        connect_status.set_text(&t("أدخل معرّف العميل أولاً."));
                        return;
                    };
                    if provider.secret_key().is_some() && client_secret.is_none() {
                        connect_status.set_text(&t("أدخل سرّ العميل أولاً."));
                        return;
                    }
                    if let Some(id) = connect_timer.take() {
                        id.remove();
                    }
                    connect_status.set_text(&t("جارٍ بدء تفويض الجهاز…"));

                    let work_core = connect_core.clone();
                    let work_id = client_id.clone();
                    let done_core = connect_core.clone();
                    let done_main = connect_main.clone();
                    let done_device = connect_device.clone();
                    let done_root = connect_root.clone();
                    let done_reload = connect_reload.clone();
                    let done_timer = connect_timer.clone();
                    let done_status = connect_status.clone();
                    let done_id = client_id.clone();
                    let done_secret = client_secret.clone();
                    run_blocking(
                        "nuvio-device-start",
                        move || match provider {
                            Provider::Trakt => work_core
                                .runtime
                                .block_on(tracking::trakt_start(
                                    &work_core.app_store,
                                    work_core.active_profile(),
                                    &work_id,
                                ))
                                .map(|value| DeviceStart {
                                    user_code: value.user_code,
                                    verification_url: value.verification_url,
                                    interval_secs: value.interval_secs,
                                    device_code: String::new(),
                                }),
                            Provider::Simkl => work_core
                                .runtime
                                .block_on(simkl::device_code(&work_id))
                                .map(|value| DeviceStart {
                                    user_code: value.user_code,
                                    verification_url: value.verification_url,
                                    interval_secs: value.interval,
                                    device_code: value.device_code,
                                }),
                            Provider::Mdblist => work_core
                                .runtime
                                .block_on(tracking::mdblist_start(
                                    &work_core.app_store,
                                    work_core.active_profile(),
                                    &work_id,
                                ))
                                .map(|value| DeviceStart {
                                    user_code: value.user_code,
                                    verification_url: value.verification_url,
                                    interval_secs: value.interval_secs,
                                    device_code: String::new(),
                                }),
                        },
                        move |started| match started {
                            Ok(started) => {
                                done_main.set_visible(false);
                                show_device_panel(
                                    &done_main,
                                    &done_device,
                                    &done_root,
                                    &done_core,
                                    provider,
                                    started,
                                    &done_id,
                                    done_secret.as_deref(),
                                    &done_reload,
                                    &done_timer,
                                );
                            }
                            Err(error) => {
                                done_status.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر بدء التفويض: {}", &[format!("{}", error)]))
                            }
                        },
                    );
                });
                main.append(&connect);
                if provider == Provider::Simkl {
                    let browser = Button::with_label(&t("تفويض بالمتصفح (nuvio://)"));
                    browser.add_css_class("secondary");
                    {
                        let core = core.clone();
                        let root = root.clone();
                        let status = status.clone();
                        browser.connect_clicked(move |_| {
                            let Some(client_id) = tracking_value(&core, provider.client_key()) else {
                                status.set_text(&t("أدخل معرّف عميل Simkl أولاً."));
                                return;
                            };
                            match nuvio_app::services::tracking::simkl_authorize_url(
                                &core.app_store,
                                core.active_profile(),
                                &client_id,
                            ) {
                                Ok(url) => {
                                    open_url(&root, &url);
                                    status.set_text(&t("افتح المتصفح وأكّد التفويض؛ سيعود Nuvio عبر nuvio://auth/simkl."));
                                }
                                Err(error) => status.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر بدء التفويض: {}", &[format!("{}", error)])),
                            }
                        });
                    }
                    main.append(&browser);
                }
            }
            if provider != Provider::Mdblist || !view.from_build {
                match provider {
                    Provider::Trakt | Provider::Simkl => {
                        let id_entry = Entry::new();
                        id_entry.set_visibility(false);
                        id_entry.set_placeholder_text(Some(&t("معرّف العميل")));
                        let save_id = Button::with_label(&t("حفظ المعرّف"));
                        save_id.add_css_class("secondary");
                        {
                            let cred_core = core.clone();
                            let cred_entry = id_entry.clone();
                            let cred_reload = reload_all.clone();
                            save_id.connect_clicked(move |_| {
                                let value = cred_entry.text().trim().to_string();
                                cred_entry.set_text("");
                                let _ = cred_core.app_store.set_tracking_credential(
                                    cred_core.active_profile(),
                                    provider.client_key().to_string(),
                                    value,
                                );
                                cred_reload();
                            });
                        }
                        let id_row = GtkBox::new(Orientation::Horizontal, 8);
                        id_row.set_direction(crate::gtk_ui::i18n::text_direction());
                        id_row.append(&save_id);
                        id_row.append(&id_entry);
                        main.append(&id_row);
                        if let Some(secret_key) = provider.secret_key() {
                            let secret_entry = Entry::new();
                            secret_entry.set_visibility(false);
                            secret_entry.set_placeholder_text(Some(&t("سرّ العميل")));
                            let save_secret = Button::with_label(&t("حفظ السرّ"));
                            save_secret.add_css_class("secondary");
                            {
                                let cred_core = core.clone();
                                let cred_entry = secret_entry.clone();
                                let cred_reload = reload_all.clone();
                                save_secret.connect_clicked(move |_| {
                                    let value = cred_entry.text().trim().to_string();
                                    cred_entry.set_text("");
                                    let _ = cred_core.app_store.set_tracking_credential(
                                        cred_core.active_profile(),
                                        secret_key.to_string(),
                                        value,
                                    );
                                    cred_reload();
                                });
                            }
                            let secret_row = GtkBox::new(Orientation::Horizontal, 8);
                            secret_row.set_direction(crate::gtk_ui::i18n::text_direction());
                            secret_row.append(&save_secret);
                            secret_row.append(&secret_entry);
                            main.append(&secret_row);
                        }
                    }
                    Provider::Mdblist => main.append(&muted(&t("يُقرأ معرّف عميل MDBList من إعدادات البناء فقط."),
                    )),
                }
            }
        })
    };
    rebuild();

    TrackingCard {
        widget: card,
        rebuild,
    }
}

#[allow(clippy::too_many_arguments)]
fn show_device_panel(
    main: &GtkBox,
    device: &GtkBox,
    root: &GtkBox,
    core: &Arc<nuvio_app::AppCore>,
    provider: Provider,
    started: DeviceStart,
    client_id: &str,
    client_secret: Option<&str>,
    reload_all: &Rc<dyn Fn()>,
    timer: &Rc<Cell<Option<glib::SourceId>>>,
) {
    while let Some(child) = device.first_child() {
        device.remove(&child);
    }
    device.set_visible(true);

    let title = Label::new(Some(&crate::gtk_ui::i18n::t_fmt("أدخل هذا الرمز في {}", &[format!("{}", provider.title())])));
    title.set_xalign(crate::gtk_ui::i18n::start_align());
    title.set_halign(Align::Fill);
    device.append(&title);
    device.append(&muted(&t("افتح الرابط ثم أدخل الرمز للموافقة على Nuvio. ستُحدَّث هذه الشاشة تلقائياً."),
    ));

    let code = Label::new(Some(&started.user_code));
    code.add_css_class("device-code");
    code.set_selectable(true);
    code.set_xalign(0.5);
    code.set_halign(Align::Fill);
    device.append(&code);

    let open = Button::with_label(&started.verification_url);
    open.add_css_class("link");
    {
        let root = root.clone();
        let url = started.verification_url.clone();
        open.connect_clicked(move |_| open_url(&root, &url));
    }
    device.append(&open);

    let copy = Button::with_label(&t("نسخ الرمز"));
    copy.add_css_class("secondary");
    {
        let code = started.user_code.clone();
        let button = copy.clone();
        copy.connect_clicked(move |_| {
            if let Some(display) = gdk4::Display::default() {
                display.clipboard().set_text(&code);
                button.set_label(&t("تم النسخ ✓"));
            }
        });
    }
    device.append(&copy);

    let status = Label::new(Some(&t("في انتظار الموافقة…")));
    status.add_css_class("muted");
    status.set_xalign(crate::gtk_ui::i18n::start_align());
    status.set_halign(Align::Fill);
    device.append(&status);

    let cancel = Button::with_label(&t("إلغاء"));
    cancel.add_css_class("secondary");
    {
        let timer = timer.clone();
        let main = main.clone();
        let device = device.clone();
        let reload_all = reload_all.clone();
        cancel.connect_clicked(move |_| {
            if let Some(id) = timer.take() {
                id.remove();
            }
            while let Some(child) = device.first_child() {
                device.remove(&child);
            }
            device.set_visible(false);
            main.set_visible(true);
            reload_all();
        });
    }
    device.append(&cancel);

    let poll = {
        let core = core.clone();
        let main = main.clone();
        let device = device.clone();
        let reload_all = reload_all.clone();
        let timer = timer.clone();
        let profile = core.active_profile();
        let client_id = client_id.to_string();
        let client_secret = client_secret.map(str::to_string);
        let device_code = started.device_code.clone();
        Rc::new(move || {
            let core = core.clone();
            let main = main.clone();
            let device = device.clone();
            let reload_all = reload_all.clone();
            let timer = timer.clone();
            let profile = profile;
            let client_id = client_id.clone();
            let client_secret = client_secret.clone();
            let device_code = device_code.clone();
            let poll_status = status.clone();
            poll_status.set_text(&t("جارٍ التحقق من الموافقة…"));
            run_blocking(
                "nuvio-device-poll",
                move || match provider {
                    Provider::Trakt => PollOutcome::from(core.runtime.block_on(
                        tracking::trakt_poll(
                            &core.app_store,
                            profile,
                            &client_id,
                            client_secret.as_deref().unwrap_or(""),
                        ),
                    )),
                    Provider::Mdblist => PollOutcome::from(core.runtime.block_on(
                        tracking::mdblist_poll(&core.app_store, profile, &client_id),
                    )),
                    Provider::Simkl => {
                        match core
                            .runtime
                            .block_on(simkl::device_poll(&client_id, &device_code))
                        {
                            simkl::DevicePoll::Authorized(token) => {
                                let _ = core.app_store.set_tracking_token(
                                    profile,
                                    "simkl",
                                    Some(TrackingToken {
                                        access_token: token.access_token,
                                        refresh_token: if token.refresh_token.is_empty() {
                                            None
                                        } else {
                                            Some(token.refresh_token)
                                        },
                                        expires_at_epoch_ms: token.expires_at.saturating_mul(1000),
                                    }),
                                );
                                PollOutcome::Authorized
                            }
                            simkl::DevicePoll::Pending => PollOutcome::Pending,
                            simkl::DevicePoll::SlowDown => PollOutcome::SlowDown,
                            simkl::DevicePoll::Expired => {
                                PollOutcome::Failed(t("انتهت صلاحية رمز التفويض."))
                            }
                            simkl::DevicePoll::Failed(error) => PollOutcome::Failed(error),
                        }
                    }
                },
                move |outcome| {
                    match outcome {
                        PollOutcome::Authorized => {
                            if let Some(id) = timer.take() {
                                id.remove();
                            }
                            while let Some(child) = device.first_child() {
                                device.remove(&child);
                            }
                            device.set_visible(false);
                            main.set_visible(true);
                            reload_all();
                        }
                        PollOutcome::Pending | PollOutcome::SlowDown => {
                            poll_status.set_text(&t("ما زال الانتظار… أكّد الرمز في المتصفح."));
                        }
                        PollOutcome::Failed(error) => {
                            if let Some(id) = timer.take() {
                                id.remove();
                            }
                            poll_status.set_text(&crate::gtk_ui::i18n::localize(&error));
                        }
                    }
                },
            );
            glib::ControlFlow::Continue
        })
    };

    let secs = started.interval_secs.clamp(2, 3600) as u32;
    let poll_for_timer = poll.clone();
    let id = glib::timeout_add_seconds_local(secs, move || (poll_for_timer.as_ref())());
    timer.set(Some(id));
}

/// Builds the "Services" page body: tracking cards, sources, Discord and MDBList ratings.
pub fn build_services(core: Arc<nuvio_app::AppCore>, root: GtkBox, body: GtkBox) {
    body.append(&heading(&t("التتبع — Trakt / Simkl / MDBList")));

    let cards: Rc<RefCell<Vec<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(Vec::new()));
    let reload_all: Rc<dyn Fn()> = {
        let cards = cards.clone();
        Rc::new(move || {
            for card in cards.borrow().iter() {
                (card.as_ref())();
            }
        })
    };
    for provider in [Provider::Trakt, Provider::Simkl, Provider::Mdblist] {
        let card = tracking_card(&core, &root, provider, &reload_all);
        cards.borrow_mut().push(card.rebuild.clone());
        body.append(&card.widget);
    }

    build_provider_keys(&core, &body);
    build_sources(&core, &body);
    build_discord(&core, &body);
    build_mdblist(&core, &body);
}

fn build_provider_keys(core: &Arc<nuvio_app::AppCore>, body: &GtkBox) {
    body.append(&heading(&t("مفاتيح المزودين (متزامنة مع الحساب)")));
    let profile = core.active_profile();
    let creds = core
        .app_store
        .provider_credentials()
        .ok()
        .and_then(|all| all.get(&profile).cloned())
        .unwrap_or_default();
    let tmdb = Entry::new();
    tmdb.set_text(creds.get("tmdb").map(String::as_str).unwrap_or(""));
    tmdb.set_visibility(false);
    tmdb.set_hexpand(true);
    let mdblist = Entry::new();
    mdblist.set_text(creds.get("mdblist").map(String::as_str).unwrap_or(""));
    mdblist.set_visibility(false);
    mdblist.set_hexpand(true);
    let save = Button::with_label(&t("حفظ المفاتيح"));
    save.add_css_class("primary");
    let note = muted(&t("تُحفظ هنا وتُرسل إلى حساب Nuvio في المزامنة التالية، ثم تصل إلى بقية أجهزتك."));
    {
        let core = core.clone();
        let note = note.clone();
        let tmdb = tmdb.clone();
        let mdblist = mdblist.clone();
        save.connect_clicked(move |_| {
            let profile = core.active_profile();
            let mut all = core.app_store.provider_credentials().unwrap_or_default();
            let mut keys = all.remove(&profile).unwrap_or_default();
            let tmdb_key = tmdb.text().trim().to_string();
            let mdblist_key = mdblist.text().trim().to_string();
            if tmdb_key.is_empty() {
                keys.remove("tmdb");
            } else {
                keys.insert("tmdb".into(), tmdb_key);
            }
            if mdblist_key.is_empty() {
                keys.remove("mdblist");
            } else {
                keys.insert("mdblist".into(), mdblist_key);
            }
            match core.app_store.set_provider_credentials(profile, keys) {
                Ok(()) => note.set_text(&t("✓ تم الحفظ. ستُزامَن عند أقرب مزامنة.")),
                Err(error) => note.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر الحفظ: {}", &[format!("{}", error)])),
            }
        });
    }
    body.append(&row("TMDB API key", &tmdb));
    body.append(&row("MDBList API key", &mdblist));
    body.append(&save);
    body.append(&note);
}

fn build_sources(core: &Arc<nuvio_app::AppCore>, body: &GtkBox) {
    body.append(&heading(&t("مصادر المكتبة ومتابعة المشاهدة")));
    let profile = core.active_profile();
    let settings = core.app_store.profile_settings(profile).unwrap_or_default();
    let trakt = tracking_view(core, Provider::Trakt);
    let simkl = tracking_view(core, Provider::Simkl);
    let mdblist = tracking_view(core, Provider::Mdblist);

    let mut names = vec!["Nuvio"];
    let mut values = vec!["nuvio".to_string()];
    if trakt.connected {
        names.push("Trakt");
        values.push("trakt".into());
    }
    if simkl.connected {
        names.push("Simkl");
        values.push("simkl".into());
    }
    if mdblist.connected {
        names.push("MDBList");
        values.push("mdblist".into());
    }

    for (label, current, field) in [
        (t("مصدر المكتبة"), settings.player.library_source.as_str(), 0),
        (t("مصدر تقدّم التشغيل"), settings.player.progress_source.as_str(), 1),
    ] {
        let dropdown = DropDown::from_strings(&names);
        let selected = values.iter().position(|value| value == current).unwrap_or(0);
        dropdown.set_selected(selected as u32);
        let core = core.clone();
        let values = values.clone();
        dropdown.connect_selected_notify(move |drop| {
            let value = values[drop.selected() as usize].clone();
            let _ = core.app_store.update_profile_settings(core.active_profile(), |settings| {
                if field == 0 {
                    settings.player.library_source = value.clone();
                } else {
                    settings.player.progress_source = value.clone();
                }
            });
        });
        body.append(&row(&label, &dropdown));
    }
    body.append(&muted(&t("تظهر الخدمات المتصلة فقط؛ اتصل بها أولاً ثم اختر المصدر.")));
}

fn build_discord(core: &Arc<nuvio_app::AppCore>, body: &GtkBox) {
    body.append(&heading("Discord"));
    let profile = core.active_profile();
    let settings = core.app_store.profile_settings(profile).unwrap_or_default();
    let toggle = Switch::new();
    toggle.set_active(settings.discord_rpc_enabled);
    {
        let core = core.clone();
        toggle.connect_state_set(move |_, active| {
            let _ = core.app_store.update_profile_settings(core.active_profile(), |settings| {
                settings.discord_rpc_enabled = active;
            });
            if !active {
                discord::publish(None);
            }
            glib::Propagation::Proceed
        });
    }
    body.append(&row(&t("حضور Discord أثناء التشغيل"), &toggle));
    body.append(&muted(&t("يعرض ما تشاهده على Discord. لا يؤثّر إذا كان Discord غير مفتوح."),
    ));
}

fn build_mdblist(core: &Arc<nuvio_app::AppCore>, body: &GtkBox) {
    body.append(&heading("MDBList Ratings"));
    let profile = core.active_profile();
    let view = mdblist::view(&core.app_store, profile);

    let enabled = Switch::new();
    enabled.set_active(view.enabled);
    body.append(&row(&t("تفعيل التقييمات الخارجية"), &enabled));

    let key = Entry::new();
    key.set_visibility(false);
    key.set_placeholder_text(Some(&(if view.api_key_set {
        t("••••••••")
    } else {
        t("الصق مفتاح MDBList")
    })));
    let save = Button::with_label(&t("حفظ المفتاح"));
    save.add_css_class("secondary");
    let status = muted(&(if view.api_key_from_account {
        t("مفتاح متزامن من الحساب.")
    } else if view.api_key_from_original {
        t("مفتاح من تطبيق Nuvio الأصلي.")
    } else if view.api_key_set {
        t("مفتاح مهيّأ.")
    } else {
        t("بدون مفتاح: التقييمات غير متاحة.")
    }));
    let key_row = GtkBox::new(Orientation::Horizontal, 8);
    key_row.set_direction(crate::gtk_ui::i18n::text_direction());
    key_row.append(&save);
    key_row.append(&key);
    body.append(&key_row);

    let ratings: [(&str, &str); 8] = [
        ("imdb", "IMDb"),
        ("tmdb", "TMDB"),
        ("tomatoes", "Rotten Tomatoes"),
        ("metacritic", "Metacritic"),
        ("trakt", "Trakt"),
        ("letterboxd", "Letterboxd"),
        ("audience", "Audience"),
        ("mal", "MyAnimeList"),
    ];
    let mut switches: Vec<(String, Switch)> = Vec::new();
    for (provider, label) in ratings {
        let toggle = Switch::new();
        let active = match provider {
            "imdb" => view.use_imdb,
            "tmdb" => view.use_tmdb,
            "tomatoes" => view.use_tomatoes,
            "metacritic" => view.use_metacritic,
            "trakt" => view.use_trakt,
            "letterboxd" => view.use_letterboxd,
            "audience" => view.use_audience,
            "mal" => view.use_mal,
            _ => false,
        };
        toggle.set_active(active);
        body.append(&row(label, &toggle));
        switches.push((provider.to_string(), toggle));
    }
    let switches = Rc::new(switches);

    let apply: Rc<dyn Fn(Option<String>)> = {
        let core = core.clone();
        let switches = switches.clone();
        let enabled = enabled.clone();
        let status = status.clone();
        Rc::new(move |api_key: Option<String>| {
            let mut input = mdblist::SettingsInput {
                enabled: enabled.is_active(),
                api_key,
                ..Default::default()
            };
            for (provider, toggle) in switches.iter() {
                let active = toggle.is_active();
                match provider.as_str() {
                    "imdb" => input.use_imdb = active,
                    "tmdb" => input.use_tmdb = active,
                    "tomatoes" => input.use_tomatoes = active,
                    "metacritic" => input.use_metacritic = active,
                    "trakt" => input.use_trakt = active,
                    "letterboxd" => input.use_letterboxd = active,
                    "audience" => input.use_audience = active,
                    "mal" => input.use_mal = active,
                    _ => {}
                }
            }
            match mdblist::update(&core.app_store, core.active_profile(), input) {
                Ok(next) => status.set_text(&(if next.api_key_set {
                    t("✓ تم الحفظ.")
                } else {
                    t("تم الحفظ (بدون مفتاح).")
                })),
                Err(error) => status.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر الحفظ: {}", &[format!("{}", error)])),
            }
        })
    };
    {
        let apply = apply.clone();
        save.connect_clicked(move |_| {
            let value = key.text().trim().to_string();
            key.set_text("");
            apply(if value.is_empty() { None } else { Some(value) });
        });
    }
    for (_, toggle) in switches.iter() {
        let apply = apply.clone();
        toggle.connect_state_set(move |_, _| {
            apply(None);
            glib::Propagation::Proceed
        });
    }
    {
        let apply = apply.clone();
        enabled.connect_state_set(move |_, _| {
            apply(None);
            glib::Propagation::Proceed
        });
    }
    body.append(&status);
    body.append(&muted(&t("تُزامن المفاتيح مع حساب Nuvio؛ تظهر التقييمات في شاشة التفاصيل."),
    ));
}

/// Builds the editable Debrid page (connected services + API keys).
pub fn build_debrid(core: Arc<nuvio_app::AppCore>, body: GtkBox) {
    let profile = core.active_profile();
    let saved = debrid::settings(&core.app_store, profile);

    let enabled = Switch::new();
    enabled.set_active(saved.enabled);
    {
        let core = core.clone();
        let enabled_for_signal = enabled.clone();
        enabled.connect_state_set(move |_, active| {
            let input = debrid::SettingsInput {
                enabled: active,
                ..Default::default()
            };
            let core = core.clone();
            let enabled = enabled_for_signal.clone();
            run_blocking(
                "nuvio-debrid-toggle",
                move || {
                    core.runtime
                        .block_on(debrid::update(&core.app_store, core.active_profile(), input))
                },
                move |result| {
                    if let Ok(view) = result {
                        enabled.set_sensitive(view.active.is_some());
                    }
                },
            );
            glib::Propagation::Proceed
        });
    }
    body.append(&row(&t("تفعيل حل روابط Debrid"), &enabled));
    body.append(&muted(&t("يحوّل مصادر Debrid إلى رابط مباشر قبل التشغيل. لا يمكن التفعيل بلا مفتاح متصل."),
    ));

    let list = GtkBox::new(Orientation::Vertical, 10);
    list.set_direction(crate::gtk_ui::i18n::text_direction());
    body.append(&list);
    let status = muted("");
    body.append(&status);

    let reload: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let reload_fn: Rc<dyn Fn()> = {
        let core = core.clone();
        let list = list.clone();
        let enabled = enabled.clone();
        let status = status.clone();
        let slot = reload.clone();
        Rc::new(move || {
            let core = core.clone();
            let list = list.clone();
            let enabled = enabled.clone();
            let status = status.clone();
            let slot = slot.clone();
            status.set_text(&t("جارٍ تحميل حالة المزوّدين…"));
            let core_work = core.clone();
            let list = list.clone();
            let enabled = enabled.clone();
            let status = status.clone();
            let slot = slot.clone();
            run_blocking(
                "nuvio-debrid-view",
                move || {
                    core_work
                        .runtime
                        .block_on(debrid::view(&core_work.app_store, core_work.active_profile()))
                },
                move |view| {
                    while let Some(child) = list.first_child() {
                        list.remove(&child);
                    }
                    enabled.set_active(view.enabled);
                    enabled.set_sensitive(view.active.is_some());
                    status.set_text("");
                    for provider in view.providers {
                        let mut description = if provider.from_account {
                            t("مفتاح متزامن من الحساب.")
                        } else if provider.from_original {
                            t("مفتاح من التطبيق الأصلي.")
                        } else if provider.connected {
                            match &provider.account {
                                Some(account) => crate::gtk_ui::i18n::t_fmt("متصل · {}", &[format!("{}", account)]),
                                None => t("متصل"),
                            }
                        } else {
                            t("بدون مفتاح: الصق مفتاح API.")
                        };
                        if view.active == Some(provider.id) {
                            description.push_str(&t(" · قيد الاستخدام"));
                        }
                        let row_box = GtkBox::new(Orientation::Vertical, 6);
                        row_box.set_direction(crate::gtk_ui::i18n::text_direction());
                        row_box.add_css_class("episode-row");
                        let title = Label::new(Some(&format!(
                            "{} — {}",
                            provider.label, description
                        )));
                        title.set_xalign(crate::gtk_ui::i18n::start_align());
                        title.set_halign(Align::Fill);
                        title.set_wrap(true);
                        title.set_max_width_chars(80);
                        row_box.append(&title);

                        let key_entry = Entry::new();
                        key_entry.set_visibility(false);
                        key_entry.set_placeholder_text(Some(&(if provider.connected {
                            t("••••••••")
                        } else {
                            t("الصق المفتاح")
                        })));
                        let key_row = GtkBox::new(Orientation::Horizontal, 8);
                        key_row.set_direction(crate::gtk_ui::i18n::text_direction());
                        let save = Button::with_label(&t("حفظ"));
                        save.add_css_class("secondary");
                        key_row.append(&save);
                        key_row.append(&key_entry);
                        row_box.append(&key_row);

                        let actions = GtkBox::new(Orientation::Horizontal, 8);
                        actions.set_direction(crate::gtk_ui::i18n::text_direction());
                        if provider.connected && view.active != Some(provider.id) {
                            let use_button = Button::with_label(&t("استخدام"));
                            use_button.add_css_class("secondary");
                            let core = core.clone();
                            let id = provider.id.to_string();
                            let slot = slot.clone();
                            let enabled = enabled.clone();
                            use_button.connect_clicked(move |_| {
                                let input = debrid::SettingsInput {
                                    enabled: enabled.is_active(),
                                    active: Some(id.clone()),
                                    ..Default::default()
                                };
                                apply_debrid(&core, input, &slot);
                            });
                            actions.append(&use_button);
                        }
                        if provider.connected {
                            let remove = Button::with_label(&t("إزالة المفتاح"));
                            remove.add_css_class("secondary");
                            let core = core.clone();
                            let id = provider.id.to_string();
                            let active = view.active.unwrap_or("");
                            let slot = slot.clone();
                            let enabled = enabled.clone();
                            remove.connect_clicked(move |_| {
                                let mut keys = BTreeMap::new();
                                keys.insert(id.clone(), Some(String::new()));
                                let input = debrid::SettingsInput {
                                    enabled: enabled.is_active(),
                                    keys,
                                    active: if active == id {
                                        Some(String::new())
                                    } else {
                                        None
                                    },
                                    ..Default::default()
                                };
                                apply_debrid(&core, input, &slot);
                            });
                            actions.append(&remove);
                        }
                        row_box.append(&actions);

                        {
                            let core = core.clone();
                            let id = provider.id.to_string();
                            let key_entry = key_entry.clone();
                            let slot = slot.clone();
                            let enabled = enabled.clone();
                            let status = status.clone();
                            let active = view.active.unwrap_or("");
                            save.connect_clicked(move |_| {
                                let key = key_entry.text().trim().to_string();
                                if key.is_empty() {
                                    status.set_text(&t("أدخل مفتاحاً أولاً."));
                                    return;
                                }
                                key_entry.set_text("");
                                let mut keys = BTreeMap::new();
                                keys.insert(id.clone(), Some(key));
                                let input = debrid::SettingsInput {
                                    enabled: enabled.is_active(),
                                    keys,
                                    active: if active.is_empty() {
                                        Some(id.clone())
                                    } else {
                                        None
                                    },
                                    ..Default::default()
                                };
                                apply_debrid(&core, input, &slot);
                            });
                        }
                        list.append(&row_box);
                    }
                },
            );
        })
    };
    *reload.borrow_mut() = Some(reload_fn.clone());
    reload_fn();
    body.append(&muted(&t("المفاتيح تُحفظ لكل بروفايل وتُزامن مع حساب Nuvio. أول مزوّد متصل يُستخدم تلقائياً."),
    ));
}

fn apply_debrid(
    core: &Arc<nuvio_app::AppCore>,
    input: debrid::SettingsInput,
    reload: &RefCell<Option<Rc<dyn Fn()>>>,
) {
    let core = core.clone();
    let reload = reload.clone();
    run_blocking(
        "nuvio-debrid-update",
        move || {
            core.runtime
                .block_on(debrid::update(&core.app_store, core.active_profile(), input))
        },
        move |result| {
            if let Err(error) = result {
                eprintln!("[gtk4] debrid update: {error}");
            }
            if let Some(reload) = reload.borrow().as_ref() {
                reload();
            }
        },
    );
}
