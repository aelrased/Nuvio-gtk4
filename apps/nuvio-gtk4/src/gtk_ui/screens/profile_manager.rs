//! Advanced profile management: create/edit/delete profiles, color, picture, avatar id and PIN.

use crate::gtk_ui::avatar;
use crate::gtk_ui::components;
use crate::gtk_ui::i18n::t;
use crate::gtk_ui::util::run_blocking;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, Entry, FlowBox, FlowBoxChild, Label, Orientation, Overlay,
    ScrolledWindow, Switch,
};
use nuvio_app::AppCore;
use nuvio_store::profiles::PROFILE_COLORS;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

pub struct ProfileManager {
    pub root: ScrolledWindow,
}

fn muted(text: &str) -> Label {
    let label = Label::new(Some(text));
    label.add_css_class("muted");
    label.set_wrap(true);
    label.set_max_width_chars(60);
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
    let label = Label::new(Some(name));
    label.set_xalign(crate::gtk_ui::i18n::start_align());
    label.set_halign(Align::Fill);
    label.set_hexpand(true);
    // Label first: the direction-aware box puts it on the reading-start side (right in
    // Arabic, left in every LTR language) with the control filling the rest.
    row.append(&label);
    row.append(control);
    row
}

#[derive(Clone)]
struct Form {
    name: Entry,
    color: Entry,
    picture: Entry,
    avatar_id: Entry,
    background_id: Entry,
    background_url: Entry,
    pin: Entry,
    primary: Switch,
    pin_enabled: Switch,
    editing: Rc<Cell<Option<i64>>>,
    form_box: Rc<RefCell<Option<GtkBox>>>,
    save: Button,
}

impl ProfileManager {
    pub fn new(core: Arc<AppCore>, on_changed: Rc<dyn Fn()>, on_close: Rc<dyn Fn()>) -> Self {
        // The manager (profile cards + edit form) is taller than short windows, and the
        // Save/Back actions sit at the very bottom of the form: it must scroll, or the
        // bottom of the form is simply unreachable.
        let content = GtkBox::new(Orientation::Vertical, 12);
        content.add_css_class("profiles-manager");
        content.set_direction(crate::gtk_ui::i18n::text_direction());
        content.set_valign(Align::Start);
        content.set_halign(Align::Fill);
        content.set_margin_top(24);
        content.set_margin_bottom(32);

        let heading = Label::new(Some(&t("إدارة البروفايلات")));
        heading.add_css_class("who-title");
        heading.set_visible(false);
        content.append(&heading);
        let done = Button::with_label(&t("مكتمل"));
        done.add_css_class("who-manage");
        done.set_halign(Align::Center);
        {
            let on_close = on_close.clone();
            done.connect_clicked(move |_| on_close());
        }
        content.append(&done);

        let name = field(&t("الاسم"), &t("اسم البروفايل"), false);
        let color = field(&t("اللون"), "#3d7bfd", false);
        let picture = field(&t("رابط الصورة"), "https://…/avatar.png", false);
        let avatar_id = field(&t("معرف صورة الكتالوج"), "1", false);
        let background_id = field(&t("معرف خلفية الكتالوج"), "1", false);
        let background_url = field(&t("رابط الخلفية"), "https://…/backdrop.jpg", false);
        let pin = field(&t("رمز PIN"), &t("أربع أرقام"), true);
        let primary = Switch::new();
        let pin_enabled = Switch::new();
        let editing: Rc<Cell<Option<i64>>> = Rc::new(Cell::new(None));
        let status = muted("");
        let save = Button::with_label(&t("+ إنشاء بروفايل"));
        save.add_css_class("primary");
        let form = Form {
            name: name.clone(),
            color: color.clone(),
            picture: picture.clone(),
            avatar_id: avatar_id.clone(),
            background_id: background_id.clone(),
            background_url: background_url.clone(),
            pin: pin.clone(),
            primary: primary.clone(),
            pin_enabled: pin_enabled.clone(),
            editing: editing.clone(),
            form_box: Rc::new(RefCell::new(None)),
            save: save.clone(),
        };

        // Colour swatches, as the original profile dialog.
        let color_picker = FlowBox::new();
        color_picker.set_selection_mode(gtk4::SelectionMode::None);
        color_picker.set_max_children_per_line(16);
        color_picker.set_row_spacing(6);
        color_picker.set_column_spacing(6);
        color_picker.set_halign(Align::Center);
        let color_buttons: Rc<RefCell<Vec<(String, Button)>>> = Rc::new(RefCell::new(Vec::new()));
        for hex in PROFILE_COLORS {
            let swatch = Button::with_label("");
            swatch.add_css_class("swatch");
            swatch.set_size_request(crate::gtk_ui::px(28), crate::gtk_ui::px(28));
            swatch.set_tooltip_text(Some(hex));
            crate::gtk_ui::sidebar::apply_color(&swatch, hex);
            {
                let form = form.clone();
                let buttons = color_buttons.clone();
                let hex = hex.to_string();
                swatch.connect_clicked(move |clicked| {
                    form.color.set_text(&hex);
                    for (value, button) in buttons.borrow().iter() {
                        if value == &hex {
                            button.add_css_class("active");
                        } else {
                            button.remove_css_class("active");
                        }
                    }
                    clicked.add_css_class("active");
                });
            }
            color_buttons.borrow_mut().push((hex.to_string(), swatch.clone()));
            let child = FlowBoxChild::new();
            child.set_child(Some(&swatch));
            child.set_focusable(false);
            color_picker.insert(&child, -1);
        }

        // Avatar catalog picker (images from the account, plus an empty choice).
        let avatar_picker = FlowBox::new();
        avatar_picker.set_selection_mode(gtk4::SelectionMode::None);
        avatar_picker.set_max_children_per_line(16);
        avatar_picker.set_row_spacing(6);
        avatar_picker.set_column_spacing(6);
        avatar_picker.set_halign(Align::Center);
        let avatar_buttons: Rc<RefCell<Vec<(String, Button)>>> = Rc::new(RefCell::new(Vec::new()));
        let none = Button::with_label("—");
        none.add_css_class("avatar-choice");
        none.set_size_request(crate::gtk_ui::px(48), crate::gtk_ui::px(48));
        none.set_tooltip_text(Some(&t("بدون صورة")));
        {
            let form = form.clone();
            none.connect_clicked(move |_| form.avatar_id.set_text(""));
        }
        let child = FlowBoxChild::new();
        child.set_child(Some(&none));
        child.set_focusable(false);
        avatar_picker.insert(&child, -1);
        for item in avatar::catalog_items() {
            let button = Button::new();
            button.add_css_class("avatar-choice");
            button.set_size_request(crate::gtk_ui::px(48), crate::gtk_ui::px(48));
            button.set_tooltip_text(Some(&item.id));
            let art = crate::gtk_ui::artwork::ArtworkWidget::new(
                crate::gtk_ui::px(48),
                crate::gtk_ui::px(48),
                24.0,
            );
            let target = art.clone();
            crate::gtk_ui::image_loader::load_texture_async(&item.image_url, move |texture| {
                target.set_texture(texture);
            });
            button.set_child(Some(&art));
            let bg = item.bg_color.clone().unwrap_or_default();
            {
                let form = form.clone();
                let buttons = avatar_buttons.clone();
                let id = item.id.clone();
                button.connect_clicked(move |clicked| {
                    form.avatar_id.set_text(&id);
                    if !bg.is_empty() {
                        form.color.set_text(&bg);
                    }
                    for (value, choice) in buttons.borrow().iter() {
                        if value == &id {
                            choice.add_css_class("active");
                        } else {
                            choice.remove_css_class("active");
                        }
                    }
                    clicked.add_css_class("active");
                });
            }
            avatar_buttons.borrow_mut().push((item.id.clone(), button.clone()));
            let child = FlowBoxChild::new();
            child.set_child(Some(&button));
            child.set_focusable(false);
            avatar_picker.insert(&child, -1);
        }

        let back = components::back_button({
            let on_close = on_close.clone();
            let form = form.clone();
            move || {
                if let Some(box_) = form.form_box.borrow().as_ref() {
                    box_.set_visible(false);
                }
                on_close();
            }
        });
        let form_box = GtkBox::new(Orientation::Vertical, 6);
        form_box.set_direction(crate::gtk_ui::i18n::text_direction());
        form_box.add_css_class("profiles-manager-form");
        form_box.set_size_request(crate::gtk_ui::px(720), -1);
        form_box.set_halign(Align::Center);
        form_box.set_visible(false);
        *form.form_box.borrow_mut() = Some(form_box.clone());
        form_box.append(&row(&t("الاسم"), &name));
        let color_label = Label::new(Some(&t("لون الصورة")));
        color_label.add_css_class("muted");
        color_label.set_xalign(crate::gtk_ui::i18n::start_align());
        color_label.set_halign(Align::Fill);
        form_box.append(&color_label);
        form_box.append(&color_picker);
        let avatar_label = Label::new(Some(&t("صورة البروفايل")));
        avatar_label.add_css_class("muted");
        avatar_label.set_xalign(crate::gtk_ui::i18n::start_align());
        avatar_label.set_halign(Align::Fill);
        form_box.append(&avatar_label);
        form_box.append(&avatar_picker);
        form_box.append(&row(&t("رابط صورة مخصص (GIF)"), &picture));
        avatar_id.set_visible(false);
        background_id.set_visible(false);
        background_url.set_visible(false);
        form_box.append(&row(&t("حماية برمز PIN"), &pin_enabled));
        form_box.append(&row(&t("رمز PIN جديد"), &pin));
        form_box.append(&row(&t("استخدام إضافات البروفايل الأساسي"), &primary));
        let actions = GtkBox::new(Orientation::Horizontal, 8);
        actions.set_direction(crate::gtk_ui::i18n::text_direction());
        actions.set_halign(Align::Center);
        actions.append(&back);
        actions.append(&save);
        form_box.append(&actions);
        form_box.append(&status);

        let list = GtkBox::new(Orientation::Horizontal, 18);
        list.set_direction(crate::gtk_ui::i18n::text_direction());
        list.set_halign(Align::Center);
        list.set_margin_top(8);
        list.set_margin_bottom(6);
        content.append(&list);
        content.append(&form_box);

        let on_changed_for_save = on_changed.clone();
        let reload_slot: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
        let reload: Rc<dyn Fn()> = {
            let core = core.clone();
            let list = list.clone();
            let status = status.clone();
            let slot = reload_slot.clone();
            let form = form.clone();
            Rc::new(move || {
                let form = form.clone();
                while let Some(child) = list.first_child() {
                    list.remove(&child);
                }
                let Ok(profiles) = core.app_store.profiles() else {
                    status.set_text(&t("تعذّرت قراءة البروفايلات."));
                    return;
                };
                for profile in &profiles.profiles {
                    let card = GtkBox::new(Orientation::Vertical, 6);
                    card.set_direction(crate::gtk_ui::i18n::text_direction());
                    card.add_css_class("profile-manage-card");
                    card.set_halign(Align::Center);
                    let avatar = crate::gtk_ui::avatar::AvatarView::new(72, "avatar-initial");
                    avatar.set_profile(profile);
                    let avatar_overlay = Overlay::new();
                    avatar_overlay.set_child(Some(&avatar.root));
                    card.append(&avatar_overlay);
                    let label = Label::new(Some(&profile.name));
                    label.set_xalign(0.5);
                    label.set_halign(Align::Center);
                    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                    label.set_max_width_chars(14);
                    card.append(&label);
                    if profile.pin_enabled {
                        let lock = Label::new(Some("🔒"));
                        lock.set_halign(Align::Center);
                        card.append(&lock);
                    }
                    let edit = Button::with_label("✎");
                    edit.add_css_class("edit-badge");
                    {
                        let form = form.clone();
                        let index = profile.index;
                        let profile = profile.clone();
                        edit.connect_clicked(move |_| {
                            form.editing.set(Some(index));
                            form.name.set_text(&profile.name);
                            form.color.set_text(&profile.avatar_color_hex);
                            form.picture.set_text(profile.avatar_url.as_deref().unwrap_or(""));
                            form.avatar_id.set_text(profile.avatar_id.as_deref().unwrap_or(""));
                            form.background_id.set_text(profile.profile_background_id.as_deref().unwrap_or(""));
                            form.background_url.set_text(profile.profile_background_url.as_deref().unwrap_or(""));
                            form.pin.set_text("");
                            form.primary.set_active(profile.uses_primary_addons);
                            form.pin_enabled.set_active(profile.pin_enabled);
                            form.save.set_label(&t("حفظ البروفايل"));
                            if let Some(box_) = form.form_box.borrow().as_ref() {
                                box_.set_visible(true);
                            }
                            // Scroll the form (and its Save/Back actions) into view.
                            form.name.grab_focus();
                        });
                    }
                    edit.set_halign(Align::Start);
                    edit.set_valign(Align::End);
                    avatar_overlay.add_overlay(&edit);
                    let delete = Button::with_label("×");
                    delete.add_css_class("delete-badge");
                    delete.set_halign(Align::End);
                    delete.set_valign(Align::Start);
                    {
                        let core = core.clone();
                        let status = status.clone();
                        let slot = slot.clone();
                        let on_changed = on_changed.clone();
                        let index = profile.index;
                        delete.connect_clicked(move |button| {
                            if button.label().as_deref() != Some(t("تأكيد؟").as_str()) {
                                button.set_label(&t("تأكيد؟"));
                                return;
                            }
                            match core.app_store.delete_profile(index) {
                                Ok(Ok(_)) => {
                                    status.set_text(&t("تم حذف البروفايل."));
                                    on_changed();
                                    if let Some(reload) = slot.borrow().as_ref() {
                                        (reload.as_ref())();
                                    }
                                }
                                Ok(Err(error)) => status.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر الحذف: {}", &[format!("{}", error)])),
                                Err(error) => status.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر الحفظ: {}", &[format!("{}", error)])),
                            }
                        });
                    }
                    avatar_overlay.add_overlay(&delete);

                    list.append(&card);
                }
                // "+" card: create a new profile (web `.profile-gate-item.add`).
                if profiles.profiles.len() < 6 {
                    let add = Button::new();
                    add.add_css_class("profile-manage-card");
                    add.add_css_class("add");
                    let column = GtkBox::new(Orientation::Vertical, 4);
                    column.set_direction(crate::gtk_ui::i18n::text_direction());
                    column.set_halign(Align::Center);
                    let plus = Label::new(Some("+"));
                    plus.add_css_class("see-all-plus");
                    plus.set_halign(Align::Center);
                    let label = Label::new(Some(&t("إضافة بروفايل")));
                    label.set_halign(Align::Center);
                    column.append(&plus);
                    column.append(&label);
                    add.set_child(Some(&column));
                    let form = form.clone();
                    add.connect_clicked(move |_| {
                        form.editing.set(None);
                        form.name.set_text("");
                        form.color.set_text("#3d7bfd");
                        form.picture.set_text("");
                        form.avatar_id.set_text("");
                        form.background_id.set_text("");
                        form.background_url.set_text("");
                        form.pin.set_text("");
                        form.primary.set_active(false);
                        form.pin_enabled.set_active(false);
                        form.save.set_label(&t("+ إنشاء بروفايل"));
                        if let Some(box_) = form.form_box.borrow().as_ref() {
                            box_.set_visible(true);
                        }
                        form.name.grab_focus();
                    });
                    list.append(&add);
                }
                if profiles.profiles.len() >= 6 {
                    status.set_text(&t("الحد الأقصى 6 بروفايلات."));
                }
            })
        };
        {
            let core = core.clone();
            let on_changed = on_changed_for_save.clone();
            let reload = reload.clone();
            let form = form.clone();
            // A double click used to run the save twice: the first click consumed the edited
            // profile index, so the second created a *new* profile with the same name and picture.
            let saving: Rc<Cell<bool>> = Rc::new(Cell::new(false));
            save.connect_clicked(move |_| {
                if saving.replace(true) {
                    return;
                }
                let index = form.editing.get();
                let profile_name = form.name.text().trim().to_string();
                if profile_name.is_empty() {
                    status.set_text(&t("أدخل اسماً للبروفايل."));
                    saving.set(false);
                    return;
                }
                let color_hex = form.color.text().trim().to_string();
                let color_hex = if color_hex.is_empty() {
                    "#3d7bfd".to_string()
                } else {
                    color_hex
                };
                let picture_url = form.picture.text().trim().to_string();
                let avatar = form.avatar_id.text().trim().to_string();
                let background_id = form.background_id.text().trim().to_string();
                let background_url = form.background_url.text().trim().to_string();
                // A PIN typed with an Arabic keyboard must not become a different PIN on the
                // server: normalize Arabic-Indic digits to ASCII before saving.
                let pin_value: String = form
                    .pin
                    .text()
                    .chars()
                    .map(|character| match character as u32 {
                        0x0660..=0x0669 => char::from_u32(b'0' as u32 + (character as u32 - 0x0660)).unwrap_or(character),
                        0x06F0..=0x06F9 => char::from_u32(b'0' as u32 + (character as u32 - 0x06F0)).unwrap_or(character),
                        _ => character,
                    })
                    .collect();
                let pin_on = form.pin_enabled.is_active();
                let uses_primary = form.primary.is_active();
                form.save.set_sensitive(false);
                let saving = saving.clone();
                let core = core.clone();
                let on_changed = on_changed.clone();
                let reload = reload.clone();
                let status = status.clone();
                let done_form = form.clone();
                run_blocking(
                    "nuvio-profile-save",
                    move || -> Result<String, String> {
                        let index = match index {
                            Some(index) => {
                                match core.app_store.update_profile(index, &profile_name, &color_hex, uses_primary) {
                                    Ok(Ok(_)) => index,
                                    Ok(Err(error)) => return Err(error.to_string()),
                                    Err(error) => return Err(format!("{error:?}")),
                                }
                            }
                            None => match core.app_store.create_profile(&profile_name, &color_hex, uses_primary) {
                                Ok(Ok(profile)) => profile.index,
                                Ok(Err(error)) => return Err(error.to_string()),
                                Err(error) => return Err(format!("{error:?}")),
                            },
                        };
                        let _ = core.app_store.set_profile_picture(
                            index,
                            (!picture_url.is_empty()).then_some(picture_url),
                        );
                        let _ = core.app_store.set_profile_avatar(
                            index,
                            (!avatar.is_empty()).then_some(avatar),
                        );
                        let _ = core.app_store.set_profile_background(
                            index,
                            (!background_id.is_empty()).then_some(background_id),
                            (!background_url.is_empty()).then_some(background_url),
                        );
                        // Never mark a profile protected unless the account accepted the PIN:
                        // otherwise a failed set leaves a profile locked with no valid hash.
                        if pin_on && !pin_value.is_empty() {
                            core.runtime
                                .block_on(core.account.set_pin(index, &pin_value, None))
                                .map_err(|error| error.to_string())?;
                            core.app_store
                                .set_profile_pin_state(index, true)
                                .map_err(|error| error.to_string())?;
                        } else if !pin_on {
                            core.runtime
                                .block_on(core.account.clear_pin(index, None))
                                .map_err(|error| error.to_string())?;
                            core.app_store
                                .set_profile_pin_state(index, false)
                                .map_err(|error| error.to_string())?;
                        }
                        Ok(if pin_value.is_empty() {
                            t("✓ تم حفظ البروفايل.")
                        } else {
                            t("✓ تم حفظ البروفايل ورمز PIN.")
                        })
                    },
                    move |result| {
                        saving.set(false);
                        done_form.save.set_sensitive(true);
                        match result {
                            Ok(message) => {
                                status.set_text(&message);
                                // Saved: the next press creates a profile again.
                                done_form.editing.set(None);
                                done_form.name.set_text("");
                                done_form.pin.set_text("");
                                done_form.background_id.set_text("");
                                done_form.background_url.set_text("");
                                done_form.save.set_label(&t("+ إنشاء بروفايل"));
                                on_changed();
                                (reload.as_ref())();
                            }
                            // The edited profile stays selected so a retry updates it instead of
                            // creating a duplicate.
                            Err(error) => status.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر الحفظ: {}", &[format!("{}", error)])),
                        }
                    },
                );
            });
        }

        *reload_slot.borrow_mut() = Some(reload.clone());
        (reload.as_ref())();

        let root = ScrolledWindow::new();
        root.set_child(Some(&content));
        root.set_propagate_natural_height(true);
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.set_halign(Align::Fill);
        root.set_valign(Align::Fill);
        root.set_visible(false);
        Self { root }
    }
}
