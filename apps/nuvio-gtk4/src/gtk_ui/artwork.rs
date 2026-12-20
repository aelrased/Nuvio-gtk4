//! Rounded artwork widget.
//!
//! GTK4 does not clip a `Picture` to its CSS `border-radius`, so cards, posters and avatars are
//! drawn here with `Snapshot::push_rounded_clip`: the texture is scaled like `object-fit: cover`
//! and a 4 px resume bar can be painted at the bottom (the web UI draws it over the artwork).

use gtk4::glib;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use std::cell::{Cell, RefCell};

const SURFACE: (f32, f32, f32) = (28.0 / 255.0, 31.0 / 255.0, 39.0 / 255.0);
const ACCENT: (f32, f32, f32) = (61.0 / 255.0, 123.0 / 255.0, 253.0 / 255.0);

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Artwork {
        pub texture: RefCell<Option<gdk4::Texture>>,
        pub radius: Cell<f32>,
        pub progress: Cell<Option<f64>>,
        /// Fit the texture inside the tile (brand logos) instead of cover-cropping it.
        pub contain: Cell<bool>,
        pub width: Cell<i32>,
        pub height: Cell<i32>,
        pub animation_token: Cell<u64>,
        /// Runs once when the tile is first drawn: Home creates hundreds of cards and loading
        /// every cover eagerly made the first paint slow. Off-screen cards never draw, so their
        /// covers are never fetched.
        pub pending_load: RefCell<Option<Box<dyn FnOnce()>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Artwork {
        const NAME: &'static str = "NuvioArtwork";
        type Type = super::ArtworkWidget;
        type ParentType = gtk4::Widget;
    }

    impl ObjectImpl for Artwork {}

    impl WidgetImpl for Artwork {
        fn measure(&self, orientation: gtk4::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let value = if orientation == gtk4::Orientation::Horizontal {
                self.width.get()
            } else {
                self.height.get()
            };
            // The artwork is a fixed-size tile: it must never expand to fill a row (a
            // GtkFlowBox would otherwise stretch two cards across the whole window and the
            // window would grow with them).
            (value, value, value, value)
        }

        fn snapshot(&self, snapshot: &gtk4::Snapshot) {
            let widget = self.obj();
            let width = widget.width() as f32;
            let height = widget.height() as f32;
            if width <= 0.0 || height <= 0.0 {
                return;
            }
            let bounds = gtk4::graphene::Rect::new(0.0, 0.0, width, height);
            let radius = self.radius.get().min(width.min(height) / 2.0);
            let rounded = gtk4::gsk::RoundedRect::from_rect(bounds, radius);
            snapshot.push_rounded_clip(&rounded);
            snapshot.append_color(
                &gtk4::gdk::RGBA::new(SURFACE.0, SURFACE.1, SURFACE.2, 1.0),
                &bounds,
            );
            if let Some(texture) = self.texture.borrow().as_ref() {
                let (tw, th) = (texture.width() as f32, texture.height() as f32);
                if tw > 0.0 && th > 0.0 {
                    let scale = if self.contain.get() {
                        f32::min(width / tw, height / th)
                    } else {
                        f32::max(width / tw, height / th)
                    };
                    let (dw, dh) = (tw * scale, th * scale);
                    let dest = gtk4::graphene::Rect::new(
                        (width - dw) / 2.0,
                        (height - dh) / 2.0,
                        dw,
                        dh,
                    );
                    snapshot.append_texture(texture, &dest);
                }
            }
            if let Some(progress) = self.progress.get() {
                let bar = 4.0f32.min(height);
                let background = gtk4::graphene::Rect::new(0.0, height - bar, width, bar);
                snapshot.append_color(&gtk4::gdk::RGBA::new(1.0, 1.0, 1.0, 0.22), &background);
                let filled = width * progress.clamp(0.0, 1.0) as f32;
                let fill = gtk4::graphene::Rect::new(0.0, height - bar, filled, bar);
                snapshot.append_color(
                    &gtk4::gdk::RGBA::new(ACCENT.0, ACCENT.1, ACCENT.2, 1.0),
                    &fill,
                );
            }
            snapshot.pop();
            if let Some(load) = self.pending_load.borrow_mut().take() {
                glib::idle_add_local_once(load);
            }
        }
    }
}

glib::wrapper! {
    /// A rounded, cover-fitted artwork with an optional resume bar.
    pub struct ArtworkWidget(ObjectSubclass<imp::Artwork>)
        @extends gtk4::Widget, gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl ArtworkWidget {
    pub fn new(width: i32, height: i32, radius: f32) -> Self {
        let widget: Self = glib::Object::builder().build();
        widget.set_size_request(width, height);
        widget.set_overflow(gtk4::Overflow::Hidden);
        let imp = widget.imp();
        imp.width.set(width);
        imp.height.set(height);
        imp.radius.set(radius);
        widget
    }

    /// Defers `load` until the tile is first drawn (visible on screen).
    pub fn defer_load(&self, load: impl FnOnce() + 'static) {
        *self.imp().pending_load.borrow_mut() = Some(Box::new(load));
    }

    pub fn set_texture(&self, texture: gdk4::Texture) {
        *self.imp().texture.borrow_mut() = Some(texture);
        self.queue_draw();
    }

    pub fn set_contain(&self, contain: bool) {
        self.imp().contain.set(contain);
        self.queue_draw();
    }

    pub fn set_progress(&self, progress: Option<f64>) {
        self.imp().progress.set(progress);
        self.queue_draw();
    }

    /// Stops a running cover animation (the next frame sees a new token and returns).
    pub fn animation_token(&self) -> u64 {
        self.imp().animation_token.get()
    }

    pub fn bump_animation_token(&self) -> u64 {
        let imp = self.imp();
        let next = imp.animation_token.get() + 1;
        imp.animation_token.set(next);
        next
    }

    pub fn set_radius(&self, radius: f32) {
        self.imp().radius.set(radius);
        self.queue_draw();
    }
}
