//! Simple screens for the sections implemented in later phases.

use gtk4::prelude::*;
use gtk4::{Align, Box as GtkBox, Image, Label, Orientation};

pub fn placeholder(icon: &str, title: &str, note: &str) -> GtkBox {
    let root = GtkBox::new(Orientation::Vertical, 12);
    root.add_css_class("placeholder-screen");
    root.set_valign(Align::Center);
    root.set_halign(Align::Center);
    root.set_vexpand(true);
    let image = Image::from_icon_name(icon);
    image.set_pixel_size(64);
    image.add_css_class("muted");
    let heading = Label::new(Some(title));
    heading.add_css_class("screen-title");
    let note = Label::new(Some(note));
    note.add_css_class("muted");
    note.set_wrap(true);
    note.set_max_width_chars(60);
    note.set_justify(gtk4::Justification::Center);
    root.append(&image);
    root.append(&heading);
    root.append(&note);
    root
}
