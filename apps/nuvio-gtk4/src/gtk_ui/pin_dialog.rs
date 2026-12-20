//! PIN dialog for a protected profile — the web `PinDialog`/`PinPad` port.
//!
//! Four digits are collected on screen (or with the keyboard); verification always happens in
//! the account engine through Rust. The check itself is the same call the Tauri backend uses.

use crate::gtk_ui::avatar::AvatarView;
use crate::gtk_ui::i18n::t;
use crate::gtk_ui::util::run_blocking;
use gtk4::prelude::*;
use gtk4::{Align, Box as GtkBox, Button, EventControllerKey, Grid, Label, Orientation, TextDirection};
use nuvio_app::AppCore;
use nuvio_store::profiles::Profile;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

/// Keypad order, as in the original: laid out RTL it reads 3 2 1 / 6 5 4 / 9 8 7 / ⌫ 0.
const KEYS: [&str; 12] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "", "0", "back"];

fn is_arabic_digit(character: char) -> bool {
    matches!(character as u32, 0x0660..=0x0669 | 0x06F0..=0x06F9)
}

pub struct PinDialog {
    pub root: GtkBox,
    dots: Vec<Label>,
    message: Label,
    typed: Rc<RefCell<String>>,
    checking: Rc<Cell<bool>>,
    core: Arc<AppCore>,
    index: i64,
    on_unlocked: Rc<dyn Fn()>,
    on_cancel: Rc<dyn Fn()>,
}

impl PinDialog {
    pub fn new(
        core: Arc<AppCore>,
        profile: &Profile,
        on_unlocked: Rc<dyn Fn()>,
        on_cancel: Rc<dyn Fn()>,
    ) -> Rc<Self> {
        // Dimmed layer over the chooser, as `.modal-backdrop` in the web UI.
        let root = GtkBox::new(Orientation::Vertical, 0);
        root.add_css_class("pin-backdrop");
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.set_halign(Align::Fill);
        root.set_valign(Align::Fill);
        root.set_focusable(true);
        root.set_visible(false);

        let panel = GtkBox::new(Orientation::Vertical, 14);
        panel.add_css_class("pin-modal");
        panel.set_halign(Align::Center);
        panel.set_valign(Align::Center);
        panel.set_direction(crate::gtk_ui::i18n::text_direction());
        root.append(&panel);

        let avatar = AvatarView::new(64, "avatar-initial");
        avatar.set_profile(profile);
        avatar.root.set_halign(Align::Center);
        avatar.root.set_valign(Align::Center);
        avatar.root.set_hexpand(false);
        avatar.root.set_vexpand(false);
        panel.append(&avatar.root);

        let title = Label::new(Some(&format!("{} {}", t("أدخل الرقم السري لـ"), profile.name)));
        title.add_css_class("pin-title");
        panel.append(&title);

        let dots_row = GtkBox::new(Orientation::Horizontal, 14);
        dots_row.add_css_class("pin-dots");
        dots_row.set_halign(Align::Center);
        let mut dots = Vec::new();
        for _ in 0..4 {
            let dot = Label::new(None);
            dot.add_css_class("pin-dot");
            dots_row.append(&dot);
            dots.push(dot);
        }
        panel.append(&dots_row);

        let message = Label::new(None);
        message.add_css_class("pin-message");
        message.set_halign(Align::Center);
        message.set_wrap(true);
        message.set_max_width_chars(44);
        panel.append(&message);

        let grid = Grid::new();
        grid.add_css_class("pin-keys");
        grid.set_direction(crate::gtk_ui::i18n::text_direction());
        grid.set_column_spacing(8);
        grid.set_row_spacing(8);
        grid.set_halign(Align::Center);
        for (i, key) in KEYS.iter().enumerate() {
            if key.is_empty() {
                continue;
            }
            let caption = if *key == "back" { "⌫" } else { key };
            let button = Button::with_label(caption);
            button.add_css_class("pin-key");
            button.set_size_request(crate::gtk_ui::px(64), crate::gtk_ui::px(46));
            grid.attach(&button, (i % 3) as i32, (i / 3) as i32, 1, 1);
        }
        panel.append(&grid);

        let actions = GtkBox::new(Orientation::Horizontal, 8);
        actions.add_css_class("gate-actions");
        actions.set_halign(Align::Center);
        let recheck = Button::with_label(&t("لقد أزلت PIN بالفعل"));
        recheck.add_css_class("ghost");
        let other_account = Button::with_label(&t("استخدام حساب آخر"));
        other_account.add_css_class("ghost");
        actions.append(&recheck);
        actions.append(&other_account);
        panel.append(&actions);
        let switch = Button::with_label(&t("تبديل الملف الشخصي"));
        switch.add_css_class("link");
        switch.set_halign(Align::Center);
        panel.append(&switch);

        let dialog = Rc::new(Self {
            root,
            dots,
            message,
            typed: Rc::new(RefCell::new(String::new())),
            checking: Rc::new(Cell::new(false)),
            core,
            index: profile.index,
            on_unlocked,
            on_cancel,
        });

        {
            let button = dialog.clone();
            recheck.connect_clicked(move |_| button.recheck());
        }
        {
            let button = dialog.clone();
            other_account.connect_clicked(move |_| button.other_account());
        }
        {
            let button = dialog.clone();
            switch.connect_clicked(move |_| button.cancel());
        }
        for (i, key) in KEYS.iter().enumerate() {
            if key.is_empty() {
                continue;
            }
            // The attached button is the i-th key; connect it through the grid child.
            if let Some(child) = grid.child_at((i % 3) as i32, (i / 3) as i32) {
                if let Ok(button) = child.downcast::<Button>() {
                    let dialog = dialog.clone();
                    let key = (*key).to_string();
                    button.connect_clicked(move |_| dialog.press(&key));
                }
            }
        }

        let weak = Rc::downgrade(&dialog);
        let keys = EventControllerKey::new();
        keys.connect_key_pressed(move |_, keyval, _code, _state| {
            let Some(dialog) = weak.upgrade() else {
                return gtk4::glib::Propagation::Stop;
            };
            if let Some(character) = keyval.to_unicode() {
                // Arabic-Indic digits (٠١٢٣ / ۰۱۲۳) must never become a PIN digit: the account
                // stores ASCII only, so accepting them here would lock the user out.
                if is_arabic_digit(character) {
                    dialog.message.remove_css_class("pin-error");
                    dialog.message.set_label(&t("استخدم الأرقام من 0 إلى 9"));
                    return gtk4::glib::Propagation::Stop;
                }
                if character.is_ascii_digit() {
                    dialog.press(&character.to_string());
                    return gtk4::glib::Propagation::Stop;
                }
            }
            match keyval {
                gtk4::gdk::Key::BackSpace => {
                    dialog.press("back");
                    gtk4::glib::Propagation::Stop
                }
                gtk4::gdk::Key::Escape => {
                    dialog.cancel();
                    gtk4::glib::Propagation::Stop
                }
                _ => gtk4::glib::Propagation::Proceed,
            }
        });
        dialog.root.add_controller(keys);
        dialog
    }

    pub fn profile_index(&self) -> i64 {
        self.index
    }

    pub fn show(self: &Rc<Self>) {
        self.reset();
        self.root.set_visible(true);
        self.root.grab_focus();
    }

    pub fn hide(&self) {
        self.root.set_visible(false);
        self.reset();
    }

    fn reset(&self) {
        self.typed.borrow_mut().clear();
        self.checking.set(false);
        self.message.set_label("");
        self.message.remove_css_class("pin-error");
        self.paint_dots(false);
    }

    fn other_account(self: &Rc<Self>) {
        if self.checking.get() {
            return;
        }
        self.checking.set(true);
        self.message.remove_css_class("pin-error");
        self.message.set_label(&t("جارٍ تسجيل الخروج…"));
        let core = self.core.clone();
        let screen = self.clone();
        run_blocking(
            "nuvio-pin-signout",
            move || core.runtime.block_on(core.account.sign_out()),
            move |_| {
                screen.checking.set(false);
                screen.message.set_label(&t("تم تسجيل الخروج. سجّل الدخول من الإعدادات ← الحساب."));
            },
        );
    }

    fn cancel(self: &Rc<Self>) {
        self.hide();
        (self.on_cancel)();
    }

    fn paint_dots(&self, error: bool) {
        let filled = self.typed.borrow().len();
        for (index, dot) in self.dots.iter().enumerate() {
            if index < filled {
                dot.add_css_class("filled");
            } else {
                dot.remove_css_class("filled");
            }
            if error {
                dot.add_css_class("error");
            } else {
                dot.remove_css_class("error");
            }
        }
    }

    fn press(self: &Rc<Self>, key: &str) {
        if self.checking.get() {
            return;
        }
        let previous = self.typed.borrow().clone();
        let next = if key == "back" {
            previous.chars().take(previous.chars().count().saturating_sub(1)).collect()
        } else {
            format!("{previous}{key}")
        };
        let next: String = next.chars().take(4).collect();
        *self.typed.borrow_mut() = next.clone();
        self.message.set_label("");
        self.message.remove_css_class("pin-error");
        self.paint_dots(false);
        if next.chars().count() < 4 || key == "back" {
            return;
        }

        self.checking.set(true);
        self.message.set_label(&t("جارٍ التحقق…"));
        let core = self.core.clone();
        let index = self.index;
        let dialog = self.clone();
        run_blocking(
            "nuvio-pin",
            move || core.runtime.block_on(core.account.verify_pin(index, &next)),
            move |result| {
                dialog.checking.set(false);
                if result.unlocked {
                    dialog.reset();
                    (dialog.on_unlocked)();
                    return;
                }
                dialog.typed.borrow_mut().clear();
                dialog.paint_dots(true);
                dialog.message.add_css_class("pin-error");
                let message = result.message.filter(|text| !text.is_empty()).unwrap_or_else(|| t("رقم PIN غير صحيح"));
                dialog.message.set_label(&message);
            },
        );
    }

    fn recheck(self: &Rc<Self>) {
        if self.checking.get() {
            return;
        }
        self.checking.set(true);
        self.message.set_label(&t("جارٍ التحقق…"));
        self.message.remove_css_class("pin-error");
        let core = self.core.clone();
        let index = self.index;
        let dialog = self.clone();
        run_blocking(
            "nuvio-pin-refresh",
            move || core.runtime.block_on(core.account.refresh_pin(index)),
            move |result| {
                dialog.checking.set(false);
                if result == Some(false) {
                    dialog.reset();
                    (dialog.on_unlocked)();
                } else {
                    dialog.message.set_label(&t(
                        "تعذر تأكيد الإزالة: يجب أن تكون متصلًا بالإنترنت وبالحساب الذي يملك هذا الملف الشخصي.",
                    ));
                }
            },
        );
    }
}
