//! Collapsed (84 px) sidebar that expands to 196 px on hover, like the original web UI.

use crate::gtk_ui::avatar::AvatarView;
use crate::gtk_ui::i18n::{t, tr};
use crate::gtk_ui::px;
use gtk4::prelude::*;
use gtk4::{Align, Box as GtkBox, Button, Image, Label, Orientation, Revealer, RevealerTransitionType};
use nuvio_store::profiles::Profile;
use std::cell::Cell;
use std::rc::Rc;

pub const COLLAPSED_WIDTH: i32 = 84;
pub const EXPANDED_WIDTH: i32 = 196;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NavRoute {
    Home,
    LiveTv,
    Search,
    Library,
    Settings,
}

impl NavRoute {
    pub fn stack_name(self) -> &'static str {
        match self {
            NavRoute::Home => "home",
            NavRoute::LiveTv => "livetv",
            NavRoute::Search => "search",
            NavRoute::Library => "library",
            NavRoute::Settings => "settings",
        }
    }
}

struct NavItem {
    route: NavRoute,
    button: Button,
    label: Revealer,
}

pub struct Sidebar {
    pub root: GtkBox,
    profile_button: Button,
    profile_name: Label,
    profile_label: Revealer,
    brand_label: Revealer,
    avatar: AvatarView,
    items: Vec<NavItem>,
    expanded: Cell<bool>,
}

impl Sidebar {
    pub fn new(
        on_nav: impl Fn(NavRoute) + 'static,
        on_profile: impl Fn() + 'static,
        lang: &'static str,
    ) -> Rc<Self> {
        let root = GtkBox::new(Orientation::Vertical, 6);
        root.add_css_class("sidebar");
        root.set_size_request(px(COLLAPSED_WIDTH), -1);
        root.set_valign(Align::Fill);

        // Brand: the app's own logo image + name (revealed on hover), as the web sidebar.
        let brand = GtkBox::new(Orientation::Horizontal, 14);
        brand.add_css_class("brand");
        brand.set_halign(Align::Start);
        let bytes = glib::Bytes::from_static(include_bytes!("../../assets/nuvio-astra-128.png"));
        let logo = match gdk4::Texture::from_bytes(&bytes) {
            Ok(texture) => Image::from_paintable(Some(&texture)),
            Err(_) => Image::from_icon_name("video-display-symbolic"),
        };
        logo.set_pixel_size(38);
        logo.add_css_class("brand-logo");
        let brand_label = Label::new(Some("Nuvio Astra"));
        brand_label.add_css_class("brand-name");
        let brand_revealer = Revealer::new();
        brand_revealer.set_transition_type(RevealerTransitionType::SlideRight);
        brand_revealer.set_transition_duration(140);
        brand_revealer.set_reveal_child(false);
        brand_revealer.set_child(Some(&brand_label));
        brand.append(&logo);
        brand.append(&brand_revealer);
        root.append(&brand);

        let on_nav = Rc::new(on_nav);
        let mut items = Vec::new();
        // The main tabs of the current design: Home, TV, Search, Library. Settings sits at the
        // bottom, above the profile (as in the web/desktop app). Discover lives inside Search.
        for (route, icon, text) in [
            (NavRoute::Home, "go-home-symbolic", tr(lang, "home")),
            (NavRoute::LiveTv, "tv-symbolic", tr(lang, "live")),
            (NavRoute::Search, "system-search-symbolic", tr(lang, "search")),
            (NavRoute::Library, "folder-videos-symbolic", tr(lang, "library")),
        ] {
            let (button, label) = nav_button(route, icon, text);
            {
                let on_nav = on_nav.clone();
                button.connect_clicked(move |_| on_nav(route));
            }
            items.push(NavItem { route, button, label });
        }
        for item in &items {
            root.append(&item.button);
        }

        let spacer = GtkBox::new(Orientation::Vertical, 0);
        spacer.set_vexpand(true);
        root.append(&spacer);

        let divider = GtkBox::new(Orientation::Vertical, 0);
        divider.add_css_class("sidebar-divider");
        root.append(&divider);
        {
            let (button, label) = nav_button(NavRoute::Settings, "emblem-system-symbolic", tr(lang, "settings"));
            let on_nav = on_nav.clone();
            button.connect_clicked(move |_| on_nav(NavRoute::Settings));
            items.push(NavItem { route: NavRoute::Settings, button: button.clone(), label });
            root.append(&button);
        }

        // Profile button at the bottom.
        let profile_button = Button::new();
        profile_button.add_css_class("sidebar-item");
        profile_button.add_css_class("sidebar-profile");
        let profile_row = GtkBox::new(Orientation::Horizontal, 12);
        profile_row.set_halign(Align::Start);
        // Teal ring + dark gap + profile picture (or colour + initial), as the web sidebar.
        let avatar_ring = GtkBox::new(Orientation::Horizontal, 0);
        avatar_ring.set_size_request(px(40), px(40));
        avatar_ring.add_css_class("profile-ring");
        avatar_ring.set_halign(Align::Center);
        avatar_ring.set_valign(Align::Center);
        let avatar = AvatarView::new(36, "avatar-initial");
        avatar.root.add_css_class("sidebar-avatar");
        avatar_ring.append(&avatar.root);
        let profile_name = Label::new(Some(&t("الملف الشخصي")));
        profile_name.add_css_class("sidebar-label");
        profile_name.set_xalign(0.0);
        let profile_label_revealer = Revealer::new();
        profile_label_revealer.set_transition_type(RevealerTransitionType::SlideRight);
        profile_label_revealer.set_transition_duration(140);
        profile_label_revealer.set_reveal_child(false);
        profile_label_revealer.set_child(Some(&profile_name));
        profile_row.append(&avatar_ring);
        profile_row.append(&profile_label_revealer);
        profile_button.set_child(Some(&profile_row));
        profile_button.set_halign(Align::Fill);
        {
            let on_profile = Rc::new(on_profile);
            profile_button.connect_clicked(move |_| on_profile());
        }
        root.append(&profile_button);

        let sidebar = Rc::new(Self {
            root: root.clone(),
            profile_button,
            profile_name,
            profile_label: profile_label_revealer,
            brand_label: brand_revealer,
            avatar,
            items,
            expanded: Cell::new(false),
        });

        {
            let sidebar_enter = sidebar.clone();
            let motion = gtk4::EventControllerMotion::new();
            motion.connect_enter(move |_, _, _| sidebar_enter.set_expanded(true));
            let sidebar_leave = sidebar.clone();
            motion.connect_leave(move |_| sidebar_leave.set_expanded(false));
            root.add_controller(motion);
        }

        sidebar
    }

    fn set_expanded(&self, expanded: bool) {
        if self.expanded.get() == expanded {
            return;
        }
        self.expanded.set(expanded);
        self.root.set_size_request(px(if expanded { EXPANDED_WIDTH } else { COLLAPSED_WIDTH }), -1);
        for item in &self.items {
            item.label.set_reveal_child(expanded);
        }
        self.profile_label.set_reveal_child(expanded);
        self.brand_label.set_reveal_child(expanded);
    }

    /// The profile chip, used by the app to anchor its switcher popover.
    pub fn profile_button(&self) -> &Button {
        &self.profile_button
    }

    /// Ctrl+B: the keyboard reaches the rail without the mouse.
    pub fn focus_first(&self) {
        if let Some(item) = self.items.first() {
            item.button.grab_focus();
        }
    }

    /// Ctrl+Tab: keep the focus on the tab that was just opened.
    pub fn focus_route(&self, route: NavRoute) {
        for item in &self.items {
            if item.route == route {
                item.button.grab_focus();
                return;
            }
        }
    }

    /// Highlights the current section.
    pub fn set_active(&self, route: NavRoute) {
        for item in &self.items {
            if item.route == route {
                item.button.add_css_class("active");
            } else {
                item.button.remove_css_class("active");
            }
        }
    }

    pub fn set_profile(&self, profile: &Profile) {
        self.profile_name.set_text(&profile.name);
        self.avatar.set_profile(profile);
    }
}

fn nav_button(route: NavRoute, icon: &str, text: &str) -> (Button, Revealer) {
    let button = Button::new();
    button.add_css_class("sidebar-item");
    button.set_tooltip_text(Some(text));
    let row = GtkBox::new(Orientation::Horizontal, 12);
    row.set_halign(Align::Start);
    let image = Image::from_icon_name(icon);
    image.set_pixel_size(24);
    let label = Label::new(Some(text));
    label.add_css_class("sidebar-label");
    label.set_xalign(0.0);
    let revealer = Revealer::new();
    revealer.set_transition_type(RevealerTransitionType::SlideRight);
    revealer.set_transition_duration(140);
    revealer.set_reveal_child(false);
    revealer.set_child(Some(&label));
    row.append(&image);
    row.append(&revealer);
    button.set_child(Some(&row));
    button.set_halign(Align::Fill);
    let _ = route;
    (button, revealer)
}

pub fn initial(name: &str) -> String {
    name.trim().chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| t("؟"))
}

/// Round coloured background for the initial-letter avatar (one CSS provider per colour).
pub fn apply_color(widget: &impl IsA<gtk4::Widget>, hex: &str) {
    thread_local! {
        static LOADED: std::cell::RefCell<std::collections::HashSet<String>> =
            std::cell::RefCell::new(std::collections::HashSet::new());
    }
    let Some(hex) = normalize_hex(hex) else { return };
    let class = format!("avatar-color-{}", hex.trim_start_matches('#'));
    let fresh = LOADED.with(|loaded| loaded.borrow_mut().insert(class.clone()));
    widget.add_css_class(&class);
    if fresh {
        let provider = gtk4::CssProvider::new();
        provider.load_from_string(&format!(".{class} {{ background-color: {hex}; }}"));
        if let Some(display) = gtk4::gdk::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
    }
}

fn normalize_hex(value: &str) -> Option<String> {
    let trimmed = value.trim();
    let digits = trimmed.trim_start_matches('#');
    if digits.len() == 6 && digits.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(format!("#{digits}"))
    } else {
        Some("#3d7bfd".into())
    }
}
