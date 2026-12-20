//! First opening: sign in to the Nuvio account (or continue without one).
//!
//! Shown once per computer (`welcome-seen`), like the web `Welcome` screen. Signing in starts the
//! same sync as Settings → Conta; the profile chooser follows.

use crate::gtk_ui::i18n::t;
use crate::gtk_ui::util::run_blocking;
use gtk4::prelude::*;
use gtk4::{Align, Box as GtkBox, Button, Entry, Label, Orientation};
use nuvio_app::AppCore;
use std::rc::Rc;
use std::sync::Arc;

pub struct WelcomeScreen {
    pub root: GtkBox,
    core: Arc<AppCore>,
    on_done: Rc<dyn Fn()>,
    email: Entry,
    password: Entry,
    message: Label,
}

impl WelcomeScreen {
    pub fn new(core: Arc<AppCore>, on_done: Rc<dyn Fn()>) -> Rc<Self> {
        let root = GtkBox::new(Orientation::Vertical, 0);
        root.add_css_class("welcome-screen");
        root.set_direction(crate::gtk_ui::i18n::text_direction());
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.set_halign(Align::Fill);
        root.set_valign(Align::Fill);

        let card = GtkBox::new(Orientation::Vertical, 12);
        card.add_css_class("welcome-card");
        card.set_direction(crate::gtk_ui::i18n::text_direction());
        card.set_halign(Align::Center);
        card.set_valign(Align::Center);
        card.set_size_request(crate::gtk_ui::px(520), -1);
        root.append(&card);

        let bytes = glib::Bytes::from_static(include_bytes!("../../../assets/nuvio-astra-128.png"));
        let logo = match gdk4::Texture::from_bytes(&bytes) {
            Ok(texture) => gtk4::Image::from_paintable(Some(&texture)),
            Err(_) => gtk4::Image::from_icon_name("video-display-symbolic"),
        };
        logo.set_pixel_size(72);
        logo.set_halign(Align::Center);
        card.append(&logo);

        let status = core.account.status();
        let signed_in = status.configured && status.signed_in;
        let title = Label::new(Some(&if signed_in {
            t("مزامنة مع حساب Nuvio")
        } else {
            t("سجّل الدخول إلى حساب Nuvio")
        }));
        title.add_css_class("welcome-title");
        title.set_halign(Align::Center);
        card.append(&title);

        let note = Label::new(Some(&if signed_in {
            t("هذا الجهاز متصل بالحساب لكنه لم يُزامَن بعد: البروفايلات والإضافات والمكتبة والإعدادات ستصل الآن.")
        } else {
            t("البروفايلات والإضافات ومتابعة المشاهدة والمفضلة والمجموعات والإعدادات تصل تلقائياً. ما يوجد على هذا الجهاز يُحفظ مع نسخة احتياطية قبل الدمج.")
        }));
        note.add_css_class("muted");
        note.set_wrap(true);
        note.set_max_width_chars(60);
        note.set_justify(gtk4::Justification::Center);
        note.set_halign(Align::Center);
        card.append(&note);

        let email = Entry::new();
        email.set_placeholder_text(Some(&t("البريد الإلكتروني")));
        email.set_visible(!signed_in);
        let password = Entry::new();
        password.set_placeholder_text(Some(&t("كلمة المرور")));
        password.set_visibility(false);
        password.set_visible(!signed_in);
        card.append(&email);
        card.append(&password);

        let actions = GtkBox::new(Orientation::Horizontal, 8);
        actions.set_direction(crate::gtk_ui::i18n::text_direction());
        actions.set_halign(Align::Center);
        let sign_in_label = if signed_in {
            t("مزامنة الآن")
        } else {
            t("تسجيل الدخول")
        };
        let sign_in = Button::with_label(&sign_in_label);
        sign_in.add_css_class("primary");
        let skip = Button::with_label(&t("متابعة بدون حساب"));
        skip.add_css_class("link");
        actions.append(&sign_in);
        actions.append(&skip);
        card.append(&actions);

        let message = Label::new(None);
        message.add_css_class("muted");
        message.set_wrap(true);
        message.set_halign(Align::Center);
        card.append(&message);

        let screen = Rc::new(Self {
            root,
            core,
            on_done,
            email,
            password,
            message,
        });

        {
            let screen = screen.clone();
            sign_in.connect_clicked(move |_| screen.submit());
        }
        {
            let screen = screen.clone();
            skip.connect_clicked(move |_| screen.finish());
        }
        screen
    }

    fn submit(self: &Rc<Self>) {
        let status = self.core.account.status();
        let signed_in = status.configured && status.signed_in;
        if signed_in {
            self.run_sync();
            return;
        }
        let email = self.email.text().trim().to_string();
        let password = self.password.text().to_string();
        if email.is_empty() || password.is_empty() {
            self.message.set_text(&t("أدخل البريد الإلكتروني وكلمة المرور."));
            return;
        }
        self.message.set_text(&t("جارٍ تسجيل الدخول…"));
        let core = self.core.clone();
        let screen = self.clone();
        run_blocking(
            "nuvio-welcome-signin",
            move || {
                core.runtime.block_on(async {
                    core.account
                        .sign_in(&email, &password)
                        .await
                        .map_err(|error| error.to_string())?;
                    // NeedsReview is handled by the app's link dialog; the sign-in worked.
                    let _ = core.account.sync(core.active_profile(), false).await;
                    Ok::<(), String>(())
                })
            },
            move |result| match result {
                Ok(()) => {
                    screen.message.set_text(&t("تم تسجيل الدخول. جارٍ جلب البروفايلات…"));
                    screen.finish();
                }
                Err(error) => screen.message.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر تسجيل الدخول: {}", &[format!("{}", error)])),
            },
        );
    }

    fn run_sync(self: &Rc<Self>) {
        self.message.set_text(&t("جارٍ المزامنة…"));
        let core = self.core.clone();
        let screen = self.clone();
        run_blocking(
            "nuvio-welcome-sync",
            move || {
                core.runtime
                    .block_on(core.account.sync(core.active_profile(), false))
                    .map_err(|error| error.to_string())
            },
            move |result| {
                match result {
                    Ok(_) => screen.finish(),
                    Err(error) => {
                        screen.message.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّرت المزامنة الآن: {}", &[format!("{}", error)]));
                        screen.mark_done();
                    }
                }
            },
        );
    }

    fn mark_done(&self) {
        let _ = self.core.app_store.write("welcome-seen", &true);
    }

    fn finish(self: &Rc<Self>) {
        self.mark_done();
        (self.on_done)();
    }
}
