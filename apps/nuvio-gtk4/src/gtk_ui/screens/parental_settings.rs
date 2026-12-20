//! Settings → Parental controls: IMDb content warnings in details and before playback.

use crate::gtk_ui::i18n::t;
use gtk4::prelude::*;
use gtk4::{Align, Box as GtkBox, Label, Orientation, Switch};
use nuvio_app::AppCore;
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
    let row = GtkBox::new(Orientation::Horizontal, 10);
    row.set_direction(crate::gtk_ui::i18n::text_direction());
    let label = Label::new(Some(name));
    label.set_xalign(crate::gtk_ui::i18n::start_align());
    label.set_halign(Align::Fill);
    label.set_hexpand(true);
    row.append(&label);
    row.append(control);
    row
}

pub fn build(core: Arc<AppCore>, body: GtkBox) {
    let profile = core.active_profile();
    let settings = core
        .app_store
        .profile_settings(profile)
        .unwrap_or_default();
    let status = muted("");

    let guide = Switch::new();
    guide.set_active(settings.player.show_parental_guide);
    {
        let core = core.clone();
        let status = status.clone();
        guide.connect_state_set(move |_, active| {
            match core.app_store.update_profile_settings(core.active_profile(), |settings| {
                settings.player.show_parental_guide = active;
            }) {
                Ok(_) => status.set_text(&(if active {
                    t("✓ تم تفعيل تحذيرات المحتوى.")
                } else {
                    t("تم تعطيل تحذيرات المحتوى.")
                })),
                Err(error) => status.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر الحفظ: {}", &[format!("{}", error)])),
            }
            glib::Propagation::Proceed
        });
    }
    body.append(&row(&t("تحذيرات المحتوى (دليل الآباء)"), &guide));
    body.append(&muted(&t("عند تفعيله تعرض شاشة التفاصيل تحذيرات IMDb (العنف، الألفاظ، الكحول، المشاهد المخيفة…)، ويظهر تنبيه قبل تشغيل أي عنوان يحمل تحذيراً متوسطاً أو شديداً مع خيار «تشغيل على أي حال»."),
    ));
    body.append(&muted(&t("يُرسل معرّف IMDb فقط لجلب الدليل؛ لا تُرسل بيانات البروفايل أو المشاهدة."),
    ));
    body.append(&muted(&t("حماية البروفايلات نفسها (رمز PIN) تُدار من شاشة «من يشاهد؟» ← إدارة البروفايلات."),
    ));
    body.append(&status);
}
