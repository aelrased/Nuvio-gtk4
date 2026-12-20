//! Keyboard navigation shared by every screen, like the desktop build's `input/navigation.ts`:
//! the arrow keys move the focus to the nearest widget in that direction (posters, chips, tabs,
//! buttons…), the row/screen scrolls to keep it visible, and a step with nothing further scrolls
//! the current viewport by 80%. The pointer is hidden while the keyboard drives the UI and comes
//! back on the first mouse movement (the web's `nav-input` behaviour).

use gtk4::prelude::*;
use gtk4::{gdk, graphene, glib};
use std::cell::Cell;
use std::cmp::Ordering;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

impl Direction {
    pub fn from_key(key: gdk::Key) -> Option<Self> {
        match key {
            gdk::Key::Up => Some(Self::Up),
            gdk::Key::Down => Some(Self::Down),
            gdk::Key::Left => Some(Self::Left),
            gdk::Key::Right => Some(Self::Right),
            _ => None,
        }
    }

    fn horizontal(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }

    /// How far a rectangle centre lies in this direction (negative = behind).
    fn along(self, dx: f32, dy: f32) -> f32 {
        match self {
            Self::Right => dx,
            Self::Left => -dx,
            Self::Down => dy,
            Self::Up => -dy,
        }
    }
}

/// Widgets that use the arrow keys themselves keep them (caret, slider, drop-down list).
pub fn keeps_arrows(window: &gtk4::ApplicationWindow) -> bool {
    let Some(focus) = gtk4::prelude::GtkWindowExt::focus(window) else {
        return false;
    };
    focus.is::<gtk4::Entry>()
        || focus.is::<gtk4::SearchEntry>()
        || focus.is::<gtk4::TextView>()
        || focus.is::<gtk4::SpinButton>()
        || focus.is::<gtk4::Scale>()
        || focus.is::<gtk4::DropDown>()
}

/// Moves the focus one step. `reference` is the coordinate root (the visible top-level screen),
/// `content` the visible page of the content stack and `sidebar` the navigation rail: vertical
/// moves stay inside the region that owns the focus, horizontal moves may cross into the sidebar.
pub fn move_focus(
    window: &gtk4::ApplicationWindow,
    reference: &gtk4::Widget,
    content: Option<&gtk4::Widget>,
    sidebar: Option<&gtk4::Widget>,
    direction: Direction,
) -> bool {
    let mut all = Vec::new();
    collect(reference, &mut all);
    if all.is_empty() {
        return false;
    }

    let current = gtk4::prelude::GtkWindowExt::focus(window)
        .filter(|focus| all.iter().any(|candidate| candidate == focus));
    let Some(current) = current else {
        // Nothing focused yet (just opened the app, or the pointer was used before): start from
        // the first item of the visible page, never from the window's first widget.
        let Some(target) = first_visible(&all, reference, content) else {
            return false;
        };
        target.grab_focus();
        set_focus_visible(window);
        return true;
    };

    let region = content
        .filter(|page| within(&current, page))
        .or_else(|| sidebar.filter(|rail| within(&current, rail)));
    let candidates: Vec<&gtk4::Widget> = if direction.horizontal() {
        all.iter().collect()
    } else if let Some(region) = region {
        all.iter().filter(|widget| within(widget, region)).collect()
    } else {
        all.iter().collect()
    };

    if let Some(target) = nearest(&current, &candidates, reference, direction) {
        if std::env::var_os("NUVIO_GTK_DEBUG_KEYS").is_some() {
            eprintln!("[keynav] {direction:?}: {} -> {}", describe(&current), describe(&target));
        }
        target.grab_focus();
        set_focus_visible(window);
        return true;
    }
    page(&current, direction)
}

/// Everything a keyboard can reach inside `widget`, in tree order.
fn collect(widget: &gtk4::Widget, out: &mut Vec<gtk4::Widget>) {
    if !widget.is_visible() || !widget.is_mapped() {
        return;
    }
    if navigable(widget) {
        out.push(widget.clone());
    }
    let mut child = widget.first_child();
    while let Some(next) = child {
        collect(&next, out);
        child = next.next_sibling();
    }
}

fn navigable(widget: &gtk4::Widget) -> bool {
    widget.is_focusable()
        && !widget.has_css_class("nav-skip")
        && widget.is_sensitive()
        && !widget.is::<gtk4::ScrolledWindow>()
        && !widget.is::<gtk4::Viewport>()
        && !widget.is::<gtk4::Window>()
        && !widget.is::<gtk4::Popover>()
}

/// A keyboard-driven focus change must draw the theme's focus ring (`:focus-visible`): GTK only
/// sets it for focus it moved itself, not for a programmatic `grab_focus`.
fn set_focus_visible(window: &gtk4::ApplicationWindow) {
    gtk4::prelude::GtkWindowExt::set_focus_visible(window, true);
}

/// Diagnostics for `NUVIO_GTK_DEBUG_KEYS=1`.
fn describe(widget: &gtk4::Widget) -> String {
    let classes: Vec<String> = widget.css_classes().iter().map(|class| class.to_string()).collect();
    format!("{}({})", widget.type_().name(), classes.join(" "))
}

fn bounds(widget: &gtk4::Widget, reference: &gtk4::Widget) -> Option<graphene::Rect> {
    widget.compute_bounds(reference)
}

fn within(widget: &gtk4::Widget, ancestor: &gtk4::Widget) -> bool {
    let mut node = Some(widget.clone());
    while let Some(current) = node {
        if &current == ancestor {
            return true;
        }
        node = current.parent();
    }
    false
}

fn nearest(
    from: &gtk4::Widget,
    candidates: &[&gtk4::Widget],
    reference: &gtk4::Widget,
    direction: Direction,
) -> Option<gtk4::Widget> {
    let origin = bounds(from, reference)?;
    let fx = origin.x() + origin.width() / 2.0;
    let fy = origin.y() + origin.height() / 2.0;
    let mut best: Option<(f32, gtk4::Widget)> = None;
    for candidate in candidates {
        if *candidate == from {
            continue;
        }
        let Some(rect) = bounds(candidate, reference) else {
            continue;
        };
        let dx = rect.x() + rect.width() / 2.0 - fx;
        let dy = rect.y() + rect.height() / 2.0 - fy;
        let along = direction.along(dx, dy);
        if along <= 4.0 {
            continue;
        }
        let across = if direction.horizontal() { dy.abs() } else { dx.abs() };
        // Straight ahead wins over a diagonal shortcut, like the web implementation.
        let score = along + across * 2.5;
        if best.as_ref().is_none_or(|(best_score, _)| score < *best_score) {
            best = Some((score, (*candidate).clone()));
        }
    }
    best.map(|(_, widget)| widget)
}

/// Where the first arrow press should land when nothing is focused: the topmost reachable item
/// of the visible page that is actually on screen.
fn first_visible(
    all: &[gtk4::Widget],
    reference: &gtk4::Widget,
    content: Option<&gtk4::Widget>,
) -> Option<gtk4::Widget> {
    let scope: Vec<&gtk4::Widget> = match content {
        Some(page) => all.iter().filter(|widget| within(widget, page)).collect(),
        None => all.iter().collect(),
    };
    if scope.is_empty() {
        return None;
    }
    let height = reference.height() as f32;
    let mut placed: Vec<(&gtk4::Widget, graphene::Rect)> = scope
        .iter()
        .filter_map(|widget| bounds(widget, reference).map(|rect| (*widget, rect)))
        .collect();
    let mut on_screen: Vec<(&gtk4::Widget, graphene::Rect)> = placed
        .iter()
        .filter(|(_, rect)| rect.y() + rect.height() > 0.0 && rect.y() < height)
        .copied()
        .collect();
    if on_screen.is_empty() {
        on_screen = std::mem::take(&mut placed);
    }
    on_screen.sort_by(|a, b| {
        a.1.y()
            .partial_cmp(&b.1.y())
            .unwrap_or(Ordering::Equal)
            .then(a.1.x().partial_cmp(&b.1.x()).unwrap_or(Ordering::Equal))
    });
    on_screen.first().map(|(widget, _)| (*widget).clone())
}

/// No focusable item further ahead: move the nearest viewport on that axis one step, the way the
/// web navigator scrolls the row/screen by 80% and tries again.
fn page(widget: &gtk4::Widget, direction: Direction) -> bool {
    let mut node = widget.parent();
    while let Some(parent) = node {
        if let Some(scroll) = parent.downcast_ref::<gtk4::ScrolledWindow>() {
            let adjustment = if direction.horizontal() {
                scroll.hadjustment()
            } else {
                scroll.vadjustment()
            };
            let lower = adjustment.lower();
            let upper = adjustment.upper();
            let page = adjustment.page_size();
            if upper - lower > page + 1.0 {
                let step = page * 0.8;
                let delta = match direction {
                    Direction::Right | Direction::Down => step,
                    Direction::Left | Direction::Up => -step,
                };
                let value = (adjustment.value() + delta).clamp(lower, (upper - page).max(lower));
                if (value - adjustment.value()).abs() > 0.5 {
                    adjustment.set_value(value);
                    return true;
                }
            }
        }
        node = parent.parent();
    }
    false
}

thread_local! {
    static CURSOR_HIDDEN: Cell<bool> = const { Cell::new(false) };
    static NAV_GENERATION: Cell<u64> = const { Cell::new(0) };
}

/// Keyboard input hides the pointer (HTPC behaviour); the first mouse movement brings it back.
pub fn keyboard_input(window: &gtk4::ApplicationWindow) {
    if !CURSOR_HIDDEN.replace(true) {
        window.set_cursor_from_name(Some("none"));
    }
    let generation = NAV_GENERATION.get() + 1;
    NAV_GENERATION.set(generation);
    let window = window.clone();
    glib::timeout_add_local_once(Duration::from_secs(8), move || {
        if NAV_GENERATION.get() == generation {
            restore_cursor(&window);
        }
    });
}

fn restore_cursor(window: &gtk4::ApplicationWindow) {
    if CURSOR_HIDDEN.replace(false) {
        window.set_cursor(None);
    }
}

/// The pointer coming back cancels the hidden cursor immediately.
pub fn install(window: &gtk4::ApplicationWindow) {
    let target = window.clone();
    let motion = gtk4::EventControllerMotion::new();
    motion.connect_motion(move |_, _, _| restore_cursor(&target));
    window.add_controller(motion);
}
