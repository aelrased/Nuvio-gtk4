//! "من يشاهد؟" profile gate with PIN verification through the account engine.

use crate::gtk_ui::avatar::{self, AvatarView};
use crate::gtk_ui::i18n::t;
use crate::gtk_ui::pin_dialog::PinDialog;
use crate::gtk_ui::screens::profile_manager::ProfileManager;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, EventControllerMotion, FlowBox, FlowBoxChild, Label, Orientation,
};
use nuvio_app::AppCore;
use nuvio_store::profiles::Profile;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

pub struct ProfilesScreen {
    pub root: GtkBox,
    core: Arc<AppCore>,
    on_selected: Rc<dyn Fn()>,
    grid: FlowBox,
    who_card: GtkBox,
    pin: RefCell<Option<Rc<PinDialog>>>,
    heading: Label,
    manager: RefCell<Option<ProfileManager>>,
    manage_button: Button,
    tint: Rc<RefCell<Option<String>>>,
}

impl ProfilesScreen {
    pub fn new(core: Arc<AppCore>, on_selected: Rc<dyn Fn()>) -> Rc<Self> {
        // The original covers the whole window with its tinted backdrop.
        let root = GtkBox::new(Orientation::Vertical, 0);
        root.add_css_class("profiles-screen");
        root.set_direction(crate::gtk_ui::i18n::text_direction());
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.set_halign(Align::Fill);
        root.set_valign(Align::Fill);

        let bytes = glib::Bytes::from_static(include_bytes!("../../../assets/nuvio-astra-128.png"));
        let logo = match gdk4::Texture::from_bytes(&bytes) {
            Ok(texture) => gtk4::Image::from_paintable(Some(&texture)),
            Err(_) => gtk4::Image::from_icon_name("video-display-symbolic"),
        };
        logo.set_pixel_size(118);
        logo.add_css_class("who-logo");
        let who_card = GtkBox::new(Orientation::Vertical, 30);
        who_card.add_css_class("who-card");
        who_card.set_direction(crate::gtk_ui::i18n::text_direction());
        who_card.set_halign(Align::Center);
        who_card.set_valign(Align::Center);
        root.append(&who_card);
        who_card.append(&logo);

        let heading = Label::new(Some(&t("من يشاهد؟")));
        heading.add_css_class("who-title");
        who_card.append(&heading);

        let grid = FlowBox::new();
        grid.set_direction(crate::gtk_ui::i18n::text_direction());
        grid.set_selection_mode(gtk4::SelectionMode::None);
        grid.set_max_children_per_line(6);
        grid.set_min_children_per_line(1);
        grid.set_row_spacing(44);
        grid.set_column_spacing(44);
        grid.set_halign(Align::Center);
        who_card.append(&grid);

        let manage_button = Button::with_label(&t("إدارة الملفات الشخصية"));
        manage_button.add_css_class("who-manage");
        manage_button.set_halign(Align::Center);
        who_card.append(&manage_button);

        let core_for_manager = core.clone();
        let screen = Rc::new(Self {
            root,
            core,
            on_selected,
            grid,
            who_card,
            pin: RefCell::new(None),
            heading,
            manager: RefCell::new(None),
            manage_button,
            tint: Rc::new(RefCell::new(None)),
        });
        {
            let screen = screen.clone();
            let button = screen.manage_button.clone();
            button.connect_clicked(move |_| screen.show_manage());
        }
        {
            let for_change = screen.clone();
            let for_close = screen.clone();
            let manager = ProfileManager::new(
                core_for_manager.clone(),
                Rc::new(move || for_change.reload()),
                Rc::new(move || for_close.hide_manage()),
            );
            screen.root.append(&manager.root);
            *screen.manager.borrow_mut() = Some(manager);
        }
        screen.reload();
        let for_avatars = screen.clone();
        let avatar_core = screen.core.clone();
        avatar::load(&avatar_core, move || for_avatars.reload());
        screen
    }

    pub fn reload(self: &Rc<Self>) {
        while let Some(child) = self.grid.first_child() {
            self.grid.remove(&child);
        }
        let Ok(profiles) = self.core.app_store.profiles() else {
            self.heading.set_text(&t("تعذّرت قراءة البروفايلات"));
            return;
        };
        let active_color = profiles
            .profiles
            .iter()
            .find(|profile| profile.index == profiles.active)
            .map(avatar::profile_color)
            .unwrap_or_else(|| "#3d2a7a".into());
        for profile in &profiles.profiles {
            let is_active = profile.index == profiles.active;
            self.grid.insert(
                &profile_card(profile, is_active, &self.root, &self.tint, &active_color, {
                    let screen = self.clone();
                    let index = profile.index;
                    move || screen.choose(index)
                }),
                -1,
            );
        }
        set_tint(&self.root, &self.tint, &active_color);
        self.heading.set_text(&t("من يشاهد؟"));
    }

    /// Lock screen of the active protected profile (shown before the chooser at launch).
    pub fn show_pin_for(self: &Rc<Self>, index: i64) {
        self.reload();
        if let Ok(profiles) = self.core.app_store.profiles() {
            if let Some(profile) = profiles.get(index).filter(|profile| profile.pin_enabled) {
                self.show_pin(profile);
            }
        }
    }

    fn show_manage(self: &Rc<Self>) {
        self.grid.set_visible(false);
        self.manage_button.set_visible(false);
        self.hide_pin();
        // The logo/heading card only wastes vertical space the edit form needs.
        self.who_card.set_visible(false);
        if let Some(manager) = self.manager.borrow().as_ref() {
            manager.root.set_visible(true);
        }
    }

    fn hide_manage(self: &Rc<Self>) {
        if let Some(manager) = self.manager.borrow().as_ref() {
            manager.root.set_visible(false);
        }
        self.who_card.set_visible(true);
        self.grid.set_visible(true);
        self.manage_button.set_visible(true);
        self.reload();
    }

    fn choose(self: &Rc<Self>, index: i64) {
        let Ok(profiles) = self.core.app_store.profiles() else { return };
        let Some(profile) = profiles.get(index) else { return };
        let unlocked = self.core.pin_gate.lock().expect("pin gate").unlocked.contains(&index);
        if profile.pin_enabled && !unlocked {
            self.show_pin(profile);
        } else {
            self.activate(index);
        }
    }

    fn show_pin(self: &Rc<Self>, profile: &Profile) {
        self.who_card.set_visible(false);
        if let Some(manager) = self.manager.borrow().as_ref() {
            manager.root.set_visible(false);
        }
        let rebuild = self
            .pin
            .borrow()
            .as_ref()
            .is_none_or(|dialog| dialog.profile_index() != profile.index);
        if rebuild {
            if let Some(old) = self.pin.borrow_mut().take() {
                self.root.remove(&old.root);
            }
            let for_unlock = self.clone();
            let index = profile.index;
            let dialog = PinDialog::new(
                self.core.clone(),
                profile,
                Rc::new(move || {
                    for_unlock.core.unlock_profile(index);
                    for_unlock.activate(index);
                }),
                {
                    let screen = self.clone();
                    Rc::new(move || screen.hide_pin())
                },
            );
            self.root.append(&dialog.root);
            *self.pin.borrow_mut() = Some(dialog);
        }
        if let Some(dialog) = self.pin.borrow().as_ref() {
            dialog.show();
        }
    }

    fn hide_pin(&self) {
        if let Some(dialog) = self.pin.borrow().as_ref() {
            dialog.hide();
        }
        self.who_card.set_visible(true);
    }

    fn activate(self: &Rc<Self>, index: i64) {
        match self.core.app_store.set_active_profile(index) {
            Ok(Ok(_)) => (self.on_selected)(),
            Ok(Err(error)) => self.heading.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر تفعيل البروفايل: {}", &[format!("{}", error)])),
            Err(error) => self.heading.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر حفظ البروفايل: {}", &[format!("{}", error)])),
        }
    }
}

fn profile_card(
    profile: &Profile,
    is_active: bool,
    root: &GtkBox,
    tint: &Rc<RefCell<Option<String>>>,
    active_color: &str,
    on_click: impl Fn() + 'static,
) -> FlowBoxChild {
    let button = Button::new();
    button.add_css_class("profile-card");
    if is_active {
        button.add_css_class("active");
    }
    let column = GtkBox::new(Orientation::Vertical, 14);
    column.set_halign(Align::Center);

    let color = avatar::profile_color(profile);
    let ring = GtkBox::new(Orientation::Vertical, 0);
    ring.add_css_class("profile-avatar-ring");
    ring.add_css_class(&accent_class("ring", &color));
    ring.set_halign(Align::Center);
    ring.set_valign(Align::Center);

    let avatar = AvatarView::new(124, "avatar-initial-large");
    avatar.set_profile(profile);
    ring.append(&avatar.root);

    let name = Label::new(Some(&profile.name));
    name.add_css_class("profile-name");
    column.append(&ring);
    column.append(&name);
    if profile.pin_enabled {
        let lock = Label::new(Some("🔒"));
        lock.add_css_class("profile-lock");
        column.append(&lock);
    }
    button.set_child(Some(&column));
    button.connect_clicked(move |_| on_click());

    // The original blends the backdrop towards the profile under the pointer.
    let motion = EventControllerMotion::new();
    let enter_root = root.clone();
    let enter_tint = tint.clone();
    let enter_color = color.clone();
    motion.connect_enter(move |_, _, _| set_tint(&enter_root, &enter_tint, &enter_color));
    let leave_root = root.clone();
    let leave_tint = tint.clone();
    let leave_color = active_color.to_string();
    motion.connect_leave(move |_| set_tint(&leave_root, &leave_tint, &leave_color));
    button.add_controller(motion);

    let child = FlowBoxChild::new();
    child.set_child(Some(&button));
    child.set_focusable(false);
    child
}

/// Registers a CSS class for a profile colour once. GTK CSS cannot interpolate colours at
/// runtime, so the class is generated and added to the display at USER priority.
fn accent_class(kind: &str, hex: &str) -> String {
    thread_local! {
        static REGISTERED: RefCell<std::collections::HashSet<String>> =
            RefCell::new(std::collections::HashSet::new());
    }
    let clean = hex.trim_start_matches('#');
    let clean = if clean.len() == 6 && clean.bytes().all(|b| b.is_ascii_hexdigit()) {
        clean.to_ascii_lowercase()
    } else {
        "2fe7f2".to_string()
    };
    let class = format!("who-{kind}-{clean}");
    let key = format!("{kind}:{clean}");
    let fresh = REGISTERED.with(|registered| registered.borrow_mut().insert(key));
    if fresh {
        let channel = |from: usize| u8::from_str_radix(&clean[from..from + 2], 16).unwrap_or(0);
        let (r, g, b) = (channel(0), channel(2), channel(4));
        let css = if kind == "tint" {
            format!(
                ".{class} {{ background-image: radial-gradient(circle at 50% 42%, rgba({r}, {g}, {b}, 0.42), rgba(11, 10, 18, 0) 70%); }}"
            )
        } else {
            format!(
                ".profile-card.active .{class}, .profile-card:hover .{class} {{ border-color: #{clean}; box-shadow: 0 0 28px rgba({r}, {g}, {b}, 0.55); }}"
            )
        };
        let provider = gtk4::CssProvider::new();
        provider.load_from_string(&css);
        if let Some(display) = gdk4::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk4::STYLE_PROVIDER_PRIORITY_USER,
            );
        }
    }
    class
}

fn set_tint(root: &GtkBox, slot: &Rc<RefCell<Option<String>>>, hex: &str) {
    let class = accent_class("tint", hex);
    if slot.borrow().as_deref() == Some(class.as_str()) {
        return;
    }
    if let Some(previous) = slot.borrow_mut().take() {
        root.remove_css_class(&previous);
    }
    root.add_css_class(&class);
    slot.replace(Some(class));
}
