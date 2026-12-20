//! Profile avatars, resolved exactly like the web UI.
//!
//! Order: the profile's own picture (`avatar_url`), then the account's avatar catalog
//! (`avatar_id`), then a coloured circle with the first letter. The catalog is fetched once
//! through the account engine (which caches it for offline use); GTK never blocks on it.

use crate::gtk_ui::artwork::ArtworkWidget;
use crate::gtk_ui::image_loader;
use crate::gtk_ui::sidebar::{apply_color, initial};
use crate::gtk_ui::util::run_blocking;
use gtk4::prelude::*;
use gtk4::{Align, Label, Stack};
use nuvio_app::AppCore;
use nuvio_store::profiles::Profile;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

#[derive(Clone)]
pub struct CatalogAvatar {
    pub id: String,
    pub bg_color: Option<String>,
    pub image_url: String,
}

thread_local! {
    static CATALOG: RefCell<Vec<CatalogAvatar>> = const { RefCell::new(Vec::new()) };
    static LOADING: Cell<bool> = const { Cell::new(false) };
}

/// Fetches the avatar catalog in the background; `done` runs on the GTK thread.
pub fn load(core: &Arc<AppCore>, done: impl Fn() + 'static) {
    if LOADING.with(|loading| loading.get()) {
        return;
    }
    LOADING.with(|loading| loading.set(true));
    let core = core.clone();
    run_blocking(
        "nuvio-avatars",
        move || core.runtime.block_on(core.account.avatars()),
        move |result| {
            LOADING.with(|loading| loading.set(false));
            if let Ok(list) = result {
                CATALOG.with(|catalog| {
                    *catalog.borrow_mut() = list
                        .into_iter()
                        .map(|avatar| CatalogAvatar {
                            id: avatar.id,
                            bg_color: avatar.bg_color,
                            image_url: avatar.image_url,
                        })
                        .collect();
                });
            }
            done();
        },
    );
}

pub fn catalog_items() -> Vec<CatalogAvatar> {
    CATALOG.with(|catalog| catalog.borrow().clone())
}

fn catalog_avatar(id: &str) -> Option<CatalogAvatar> {
    CATALOG.with(|catalog| catalog.borrow().iter().find(|item| item.id == id).cloned())
}

/// Background of the circle: the catalog image's own colour, else the profile's colour.
pub fn profile_color(profile: &Profile) -> String {
    profile
        .avatar_id
        .as_deref()
        .and_then(catalog_avatar)
        .and_then(|item| item.bg_color)
        .filter(|color| !color.trim().is_empty())
        .unwrap_or_else(|| profile.avatar_color_hex.clone())
}

fn is_light(hex: &str) -> bool {
    let digits = hex.trim_start_matches('#');
    if digits.len() != 6 {
        return false;
    }
    let channel = |from: usize| u8::from_str_radix(&digits[from..from + 2], 16).unwrap_or(0) as f64;
    channel(0) * 0.299 + channel(2) * 0.587 + channel(4) * 0.114 > 160.0
}

/// Round picture with a letter underneath, as in `WhoIsWatching.tsx`/`Sidebar.tsx`.
pub struct AvatarView {
    pub root: Stack,
    picture: ArtworkWidget,
    initial: Label,
    generation: Rc<Cell<u32>>,
}

impl AvatarView {
    pub fn new(size: i32, initial_class: &str) -> Self {
        let size = crate::gtk_ui::px(size);
        let root = Stack::new();
        root.set_size_request(size, size);
        root.add_css_class("avatar");
        let picture = ArtworkWidget::new(size, size, size as f32 / 2.0);
        picture.add_css_class("avatar-picture");
        let initial = Label::new(None);
        initial.add_css_class(initial_class);
        initial.set_halign(Align::Center);
        initial.set_valign(Align::Center);
        root.add_named(&picture, Some("picture"));
        root.add_named(&initial, Some("initial"));
        root.set_visible_child_name("initial");
        Self {
            root,
            picture,
            initial,
            generation: Rc::new(Cell::new(0)),
        }
    }

    pub fn set_profile(&self, profile: &Profile) {
        self.generation.set(self.generation.get().wrapping_add(1));
        let item = profile.avatar_id.as_deref().and_then(catalog_avatar);
        let url = profile
            .avatar_url
            .as_deref()
            .filter(|url| image_loader::is_remote(url))
            .map(str::to_string)
            .or_else(|| item.as_ref().map(|item| item.image_url.clone()));

        self.root.set_visible_child_name("initial");
        if let Some(url) = url {
            let root = self.root.downgrade();
            let picture = self.picture.downgrade();
            let generation = self.generation.clone();
            let expected = generation.get();
            image_loader::load_texture_async(&url, move |texture| {
                if generation.get() != expected {
                    return;
                }
                if let (Some(root), Some(picture)) = (root.upgrade(), picture.upgrade()) {
                    picture.set_texture(texture);
                    root.set_visible_child_name("picture");
                }
            });
        }

        let color = item
            .as_ref()
            .and_then(|item| item.bg_color.as_deref())
            .filter(|color| !color.trim().is_empty())
            .unwrap_or(profile.avatar_color_hex.as_str());
        apply_color(&self.root, color);
        self.initial.set_text(&initial(&profile.name));
        if is_light(color) {
            self.initial.add_css_class("avatar-initial-dark");
        } else {
            self.initial.remove_css_class("avatar-initial-dark");
        }
    }
}
