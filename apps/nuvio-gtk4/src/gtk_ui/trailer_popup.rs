//! In-app trailer popup (the original's `TrailerPlayerPopup`): a dim scrim and a bottom sheet
//! with the trailer title/type and an embedded mpv surface, without opening the full player.
//! A trailer is never tracked: no progress, history or watch state is touched.

use crate::gl_loader;
use crate::gtk_ui::i18n::{localize, t, t_fmt};
use crate::player_service::PlayerSession;
use glow::HasContext;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, GLArea, Label, Orientation, Overlay, Scale, Spinner,
};
use nuvio_app::AppCore;
use nuvio_core::meta::MetaTrailer;
use nuvio_player::render_gl::MpvGlContext;
use nuvio_player::{LoadRequest, PlayerCommand, PlayerSnapshot, ResizeMode, SnapshotSink};
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

/// `trailer.displayName ?: trailer.name`, with the localized season prefix for TMDB season videos.
pub fn trailer_display_name(trailer: &MetaTrailer) -> String {
    if let Some(name) = trailer
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        return name.to_string();
    }
    let name = if trailer.name.trim().is_empty() {
        t("تريلر")
    } else {
        trailer.name.trim().to_string()
    };
    if let Some(season) = trailer.season_number {
        let prefix = t_fmt("الموسم {}", &[format!("{season}")]);
        format!("{prefix} - {name}")
    } else {
        name
    }
}

struct Pending {
    lib: PathBuf,
    handle: *mut c_void,
    on_ready: Option<Box<dyn FnOnce()>>,
}

#[derive(Clone)]
pub struct TrailerPopup {
    pub root: Overlay,
    card: GtkBox,
    handle: GtkBox,
    kind_label: Label,
    subtitle_label: Label,
    fullscreen_btn: Button,
    close_btn: Button,
    video: Overlay,
    area: GLArea,
    core: Arc<AppCore>,
    session: Rc<RefCell<Option<PlayerSession>>>,
    pending: Rc<RefCell<Option<Pending>>>,
    gl_ctx: Rc<RefCell<Option<MpvGlContext>>>,
    gl: Rc<RefCell<Option<glow::Context>>>,
    lib: Rc<RefCell<Option<PathBuf>>>,
    handle_ptr: Rc<RefCell<Option<*mut c_void>>>,
    needs_render: Arc<AtomicBool>,
    snapshots: Rc<RefCell<Option<mpsc::Receiver<PlayerSnapshot>>>>,
    loading_box: GtkBox,
    spinner: Spinner,
    error_box: GtkBox,
    error_label: Label,
    retry_btn: Button,
    controls: GtkBox,
    play_btn: Button,
    timeline: Scale,
    time_label: Label,
    mute_btn: Button,
    volume: Scale,
    fullscreen: Rc<Cell<bool>>,
    seeking: Rc<Cell<bool>>,
    seek_generation: Rc<Cell<u64>>,
    muted: Rc<Cell<bool>>,
    duration: Rc<Cell<f64>>,
    on_close: Rc<dyn Fn()>,
    on_retry: Rc<dyn Fn()>,
}

impl TrailerPopup {
    pub fn new(
        core: Arc<AppCore>,
        on_close: impl Fn() + 'static,
        on_retry: impl Fn() + 'static,
    ) -> Self {
        let gl_ctx: Rc<RefCell<Option<MpvGlContext>>> = Rc::new(RefCell::new(None));
        let gl: Rc<RefCell<Option<glow::Context>>> = Rc::new(RefCell::new(None));
        let pending: Rc<RefCell<Option<Pending>>> = Rc::new(RefCell::new(None));
        let lib: Rc<RefCell<Option<PathBuf>>> = Rc::new(RefCell::new(None));
        let handle_ptr: Rc<RefCell<Option<*mut c_void>>> = Rc::new(RefCell::new(None));
        let needs_render = Arc::new(AtomicBool::new(false));
        let snapshots: Rc<RefCell<Option<mpsc::Receiver<PlayerSnapshot>>>> =
            Rc::new(RefCell::new(None));

        let root = Overlay::new();
        root.add_css_class("trailer-overlay");
        root.set_halign(Align::Fill);
        root.set_valign(Align::Fill);
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.set_focusable(true);
        root.set_visible(false);

        let scrim = GtkBox::new(Orientation::Vertical, 0);
        scrim.add_css_class("trailer-scrim");
        scrim.set_hexpand(true);
        scrim.set_vexpand(true);
        root.set_child(Some(&scrim));

        let card = GtkBox::new(Orientation::Vertical, 12);
        card.add_css_class("trailer-sheet");
        card.set_direction(crate::gtk_ui::i18n::text_direction());
        card.set_halign(Align::Center);
        card.set_valign(Align::End);
        card.set_size_request(crate::gtk_ui::px(780), -1);
        card.set_margin_start(16);
        card.set_margin_end(16);
        card.set_margin_bottom(14);

        let handle = GtkBox::new(Orientation::Horizontal, 0);
        handle.add_css_class("trailer-handle");
        handle.set_halign(Align::Center);
        card.append(&handle);

        let header = GtkBox::new(Orientation::Horizontal, 12);
        header.set_direction(crate::gtk_ui::i18n::text_direction());
        let text_column = GtkBox::new(Orientation::Vertical, 4);
        text_column.set_direction(crate::gtk_ui::i18n::text_direction());
        text_column.set_hexpand(true);
        let kind_label = Label::new(Some(&t("تريلر")));
        kind_label.add_css_class("trailer-kind");
        kind_label.set_xalign(crate::gtk_ui::i18n::start_align());
        kind_label.set_halign(Align::Fill);
        kind_label.set_wrap(true);
        kind_label.set_lines(2);
        kind_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        let subtitle_label = Label::new(None);
        subtitle_label.add_css_class("trailer-subtitle");
        subtitle_label.set_xalign(crate::gtk_ui::i18n::start_align());
        subtitle_label.set_halign(Align::Fill);
        subtitle_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        subtitle_label.set_visible(false);
        text_column.append(&kind_label);
        text_column.append(&subtitle_label);
        header.append(&text_column);

        let fullscreen_btn = Button::from_icon_name("view-fullscreen-symbolic");
        fullscreen_btn.add_css_class("trailer-icon-btn");
        fullscreen_btn.set_tooltip_text(Some(&t("ملء الشاشة")));
        fullscreen_btn.update_property(&[gtk4::accessible::Property::Label(&t("ملء الشاشة"))]);
        let close_btn = Button::from_icon_name("window-close-symbolic");
        close_btn.add_css_class("trailer-icon-btn");
        close_btn.set_tooltip_text(Some(&t("إغلاق")));
        close_btn.update_property(&[gtk4::accessible::Property::Label(&t("إغلاق"))]);
        header.append(&fullscreen_btn);
        header.append(&close_btn);
        card.append(&header);

        let video = Overlay::new();
        video.add_css_class("trailer-video-frame");
        video.set_hexpand(true);
        video.set_overflow(gtk4::Overflow::Hidden);
        video.set_size_request(-1, crate::gtk_ui::px(410));

        let area = GLArea::new();
        area.set_hexpand(true);
        area.set_vexpand(true);
        area.set_auto_render(false);
        area.set_has_depth_buffer(false);
        area.set_has_stencil_buffer(false);
        video.set_child(Some(&area));

        let loading_box = GtkBox::new(Orientation::Vertical, 10);
        loading_box.add_css_class("trailer-loading");
        loading_box.set_halign(Align::Center);
        loading_box.set_valign(Align::Center);
        let spinner = Spinner::new();
        spinner.set_size_request(crate::gtk_ui::px(42), crate::gtk_ui::px(42));
        let loading_label = Label::new(Some(&t("جارٍ التحميل…")));
        loading_label.add_css_class("trailer-loading-label");
        loading_box.append(&spinner);
        loading_box.append(&loading_label);
        video.add_overlay(&loading_box);

        let error_box = GtkBox::new(Orientation::Vertical, 10);
        error_box.add_css_class("trailer-error");
        error_box.set_halign(Align::Center);
        error_box.set_valign(Align::Center);
        error_box.set_margin_start(24);
        error_box.set_margin_end(24);
        error_box.set_visible(false);
        let error_title = Label::new(Some(&t("تعذّر تشغيل التريلر")));
        error_title.add_css_class("trailer-error-title");
        error_title.set_halign(Align::Center);
        let error_label = Label::new(None);
        error_label.add_css_class("trailer-error-detail");
        error_label.set_wrap(true);
        error_label.set_max_width_chars(60);
        error_label.set_halign(Align::Center);
        error_label.set_justify(gtk4::Justification::Center);
        let retry_btn = Button::with_label(&t("إعادة المحاولة"));
        retry_btn.add_css_class("primary");
        retry_btn.set_halign(Align::Center);
        error_box.append(&error_title);
        error_box.append(&error_label);
        error_box.append(&retry_btn);
        video.add_overlay(&error_box);

        let controls = GtkBox::new(Orientation::Vertical, 6);
        controls.add_css_class("trailer-controls-bar");
        controls.set_valign(Align::End);
        controls.set_halign(Align::Fill);
        controls.set_visible(false);
        let timeline = Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 0.1);
        timeline.add_css_class("timeline-scale");
        timeline.add_css_class("trailer-timeline");
        timeline.set_draw_value(false);
        timeline.set_hexpand(true);
        controls.append(&timeline);

        let controls_row = GtkBox::new(Orientation::Horizontal, 8);
        let play_btn = Button::from_icon_name("media-playback-start-symbolic");
        play_btn.add_css_class("trailer-play-btn");
        play_btn.set_tooltip_text(Some(&t("تشغيل / إيقاف")));
        play_btn.update_property(&[gtk4::accessible::Property::Label(&t("تشغيل / إيقاف"))]);
        let mute_btn = Button::from_icon_name("audio-volume-high-symbolic");
        mute_btn.add_css_class("pc-btn");
        let volume = Scale::with_range(Orientation::Horizontal, 0.0, 150.0, 5.0);
        volume.add_css_class("volume-scale");
        volume.set_draw_value(false);
        volume.set_width_request(crate::gtk_ui::px(90));
        volume.set_value(100.0);
        let spacer = GtkBox::new(Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        let time_label = Label::new(Some("0:00 / 0:00"));
        time_label.add_css_class("time-label");
        controls_row.append(&play_btn);
        controls_row.append(&mute_btn);
        controls_row.append(&volume);
        controls_row.append(&spacer);
        controls_row.append(&time_label);
        controls.append(&controls_row);
        video.add_overlay(&controls);
        card.append(&video);
        root.add_overlay(&card);

        let popup = Self {
            root,
            card,
            handle,
            kind_label,
            subtitle_label,
            fullscreen_btn,
            close_btn,
            video,
            area: area.clone(),
            core,
            session: Rc::new(RefCell::new(None)),
            pending,
            gl_ctx,
            gl,
            lib,
            handle_ptr,
            needs_render,
            snapshots,
            loading_box,
            spinner,
            error_box,
            error_label,
            retry_btn,
            controls,
            play_btn,
            timeline,
            time_label,
            mute_btn,
            volume,
            fullscreen: Rc::new(Cell::new(false)),
            seeking: Rc::new(Cell::new(false)),
            seek_generation: Rc::new(Cell::new(0)),
            muted: Rc::new(Cell::new(false)),
            duration: Rc::new(Cell::new(0.0)),
            on_close: Rc::new(on_close),
            on_retry: Rc::new(on_retry),
        };

        // Render callback (GLArea).
        {
            let popup = popup.clone();
            popup.area.clone().connect_realize(move |area| {
                let pending = popup.pending.borrow_mut().take().or_else(|| {
                    let lib = popup.lib.borrow().clone()?;
                    let handle = (*popup.handle_ptr.borrow())?;
                    Some(Pending {
                        lib,
                        handle,
                        on_ready: None,
                    })
                });
                if let Some(pending) = pending {
                    popup.attach(area, pending);
                }
            });
        }
        {
            let gl_ctx = popup.gl_ctx.clone();
            let gl = popup.gl.clone();
            popup.area.clone().connect_unrealize(move |area| {
                let _ = area.make_current();
                *gl_ctx.borrow_mut() = None;
                *gl.borrow_mut() = None;
            });
        }
        {
            let gl = popup.gl.clone();
            let gl_ctx = popup.gl_ctx.clone();
            popup.area.clone().connect_render(move |area, _| {
                let fbo = if let Some(context) = gl.borrow().as_ref() {
                    unsafe {
                        context.clear_color(0.0, 0.0, 0.0, 1.0);
                        context.clear(glow::COLOR_BUFFER_BIT);
                        context.get_parameter_i32(glow::DRAW_FRAMEBUFFER_BINDING)
                    }
                } else {
                    0
                };
                if let Some(context) = gl_ctx.borrow().as_ref() {
                    let scale = area.scale_factor();
                    let width = (area.width() * scale).max(1);
                    let height = (area.height() * scale).max(1);
                    let _ = context.render(fbo, width, height);
                }
                glib::Propagation::Stop
            });
        }
        {
            let needs_render = popup.needs_render.clone();
            let area = popup.area.clone();
            glib::timeout_add_local(Duration::from_millis(16), move || {
                if needs_render.swap(false, Ordering::AcqRel) && area.is_realized() {
                    area.queue_render();
                }
                glib::ControlFlow::Continue
            });
        }
        // Snapshot poll.
        {
            let popup = popup.clone();
            glib::timeout_add_local(Duration::from_millis(100), move || {
                if !popup.root.is_visible() {
                    return glib::ControlFlow::Continue;
                }
                let latest = {
                    let mut latest = None;
                    if let Some(receiver) = popup.snapshots.borrow().as_ref() {
                        while let Ok(snapshot) = receiver.try_recv() {
                            latest = Some(snapshot);
                        }
                    }
                    latest
                };
                if let Some(snapshot) = latest {
                    popup.apply_snapshot(&snapshot);
                }
                glib::ControlFlow::Continue
            });
        }
        // Scrim and buttons.
        {
            let popup = popup.clone();
            let click = gtk4::GestureClick::new();
            click.connect_pressed(move |_, _, _, _| popup.close());
            scrim.add_controller(click);
        }
        {
            let popup = popup.clone();
            popup.close_btn.clone().connect_clicked(move |_| popup.close());
        }
        {
            let popup = popup.clone();
            popup
                .fullscreen_btn
                .clone()
                .connect_clicked(move |_| popup.toggle_fullscreen());
        }
        {
            let popup = popup.clone();
            popup.retry_btn.clone().connect_clicked(move |_| (popup.on_retry)());
        }
        {
            let popup = popup.clone();
            popup.play_btn.clone().connect_clicked(move |_| popup.toggle_pause());
        }
        {
            let popup = popup.clone();
            popup.mute_btn.clone().connect_clicked(move |_| popup.toggle_mute());
        }
        {
            let popup = popup.clone();
            popup.volume.clone().connect_value_changed(move |scale| {
                popup.command(PlayerCommand::SetVolume {
                    volume: scale.value(),
                });
            });
        }
        {
            let popup = popup.clone();
            popup.timeline.clone().connect_change_value(move |_, _scroll, value| {
                popup.seeking.set(true);
                let current = popup.seek_generation.get() + 1;
                popup.seek_generation.set(current);
                let popup_next = popup.clone();
                glib::timeout_add_local_once(Duration::from_millis(200), move || {
                    if popup_next.seek_generation.get() != current {
                        return;
                    }
                    popup_next.seeking.set(false);
                    popup_next.command(PlayerCommand::Seek {
                        seconds: value,
                        relative: false,
                    });
                });
                glib::Propagation::Proceed
            });
        }
        {
            let popup = popup.clone();
            let area = popup.area.clone();
            let click = gtk4::GestureClick::new();
            click.connect_pressed(move |_, _, _, _| popup.toggle_pause());
            area.add_controller(click);
        }

        popup
    }

    pub fn open(&self, kind: &str, display_name: &str, content_title: &str) {
        self.stop_session();
        self.apply_fullscreen(false);
        let kind = kind.trim();
        let header_type = if kind.is_empty() {
            t("تريلر")
        } else {
            kind.to_string()
        };
        self.kind_label.set_text(&header_type);
        let mut parts: Vec<String> = Vec::new();
        let title = display_name.trim();
        if !title.is_empty() && !title.eq_ignore_ascii_case(&header_type) {
            parts.push(title.to_string());
        }
        let content = content_title.trim();
        if !content.is_empty() {
            parts.push(content.to_string());
        }
        let subtitle = parts.join(" • ");
        self.subtitle_label.set_text(&subtitle);
        self.subtitle_label.set_visible(!subtitle.is_empty());

        self.error_box.set_visible(false);
        self.error_label.set_text("");
        self.controls.set_visible(false);
        self.loading_box.set_visible(true);
        self.spinner.set_visible(true);
        self.spinner.start();
        self.play_btn.set_icon_name("media-playback-start-symbolic");
        self.timeline.set_value(0.0);
        self.time_label.set_text("0:00 / 0:00");
        self.duration.set(0.0);
        self.root.set_visible(true);
        self.root.grab_focus();
    }

    pub fn play(&self, request: LoadRequest) -> Result<(), String> {
        self.stop_session();
        self.error_box.set_visible(false);
        self.controls.set_visible(false);
        self.loading_box.set_visible(true);
        self.spinner.set_visible(true);
        self.spinner.start();
        self.timeline.set_range(0.0, 100.0);
        self.timeline.set_value(0.0);
        self.time_label.set_text("0:00 / 0:00");
        self.duration.set(0.0);

        let (api, lib) = self
            .core
            .ensure_mpv_api()
            .map_err(|_| t("تعذّر فتح مشغّل المعاينة."))?;
        let sink = snapshot_sink(&self.snapshots);
        let session_id = self.core.next_session();
        let session = PlayerSession::open(api, session_id, &request, sink)
            .map_err(|_| t("تعذّر فتح مشغّل المعاينة."))?;
        let handle = session.player().raw_mpv_handle();
        *self.lib.borrow_mut() = Some(lib.clone());
        *self.handle_ptr.borrow_mut() = Some(handle);
        *self.session.borrow_mut() = Some(session);
        let session_slot = self.session.clone();
        *self.pending.borrow_mut() = Some(Pending {
            lib,
            handle,
            on_ready: Some(Box::new(move || {
                if let Some(session) = session_slot.borrow().as_ref() {
                    session.load(request);
                    session.send(PlayerCommand::SetResizeMode {
                        mode: ResizeMode::Fit,
                    });
                }
            })),
        });
        if self.area.is_realized() {
            if let Some(pending) = self.pending.borrow_mut().take() {
                self.attach(&self.area, pending);
            }
        }
        Ok(())
    }

    pub fn show_error(&self, message: &str) {
        self.stop_session();
        self.spinner.stop();
        self.loading_box.set_visible(false);
        self.controls.set_visible(false);
        self.error_label.set_text(message);
        self.error_box.set_visible(true);
    }

    pub fn close(&self) {
        self.stop_session();
        self.spinner.stop();
        self.error_box.set_visible(false);
        self.loading_box.set_visible(false);
        self.controls.set_visible(false);
        self.apply_fullscreen(false);
        self.root.set_visible(false);
        (self.on_close)();
    }

    /// Window teardown: stop the mpv core without notifying the app state.
    pub fn stop(&self) {
        self.stop_session();
        self.root.set_visible(false);
    }

    pub fn is_open(&self) -> bool {
        self.root.is_visible()
    }

    pub fn is_fullscreen(&self) -> bool {
        self.fullscreen.get()
    }

    pub fn toggle_fullscreen(&self) {
        self.apply_fullscreen(!self.fullscreen.get());
    }

    pub fn toggle_pause(&self) {
        if self.session.borrow().is_none() {
            return;
        }
        self.command(PlayerCommand::TogglePause);
    }

    pub fn seek_relative(&self, seconds: f64) {
        if self.session.borrow().is_none() {
            return;
        }
        self.command(PlayerCommand::Seek {
            seconds,
            relative: true,
        });
    }

    pub fn toggle_mute(&self) {
        let next = !self.muted.get();
        self.muted.set(next);
        self.command(PlayerCommand::SetMute { mute: next });
        self.mute_btn.set_icon_name(if next {
            "audio-volume-muted-symbolic"
        } else {
            "audio-volume-high-symbolic"
        });
    }

    fn apply_snapshot(&self, snapshot: &PlayerSnapshot) {
        if let Some(error) = snapshot.error.as_deref().filter(|error| !error.is_empty()) {
            self.show_error(&localize(error));
            return;
        }
        if snapshot.loaded || snapshot.duration > 0.0 || snapshot.time_pos > 0.0 {
            if self.loading_box.is_visible() {
                self.loading_box.set_visible(false);
                self.spinner.stop();
            }
            if !self.controls.is_visible() {
                self.controls.set_visible(true);
            }
        }
        self.play_btn.set_icon_name(if snapshot.paused {
            "media-playback-start-symbolic"
        } else {
            "media-playback-pause-symbolic"
        });
        if snapshot.duration > 0.0 {
            let previous = self.duration.replace(snapshot.duration);
            if (previous - snapshot.duration).abs() > 0.01 {
                self.timeline.set_range(0.0, snapshot.duration);
            }
            if !self.seeking.get() {
                self.timeline.set_value(snapshot.time_pos.min(snapshot.duration));
            }
            self.time_label.set_text(&format!(
                "{} / {}",
                format_time(snapshot.time_pos),
                format_time(snapshot.duration)
            ));
        }
    }

    fn apply_fullscreen(&self, on: bool) {
        self.fullscreen.set(on);
        if on {
            self.card.remove_css_class("trailer-sheet");
            self.card.add_css_class("trailer-sheet-fullscreen");
            self.card.set_halign(Align::Fill);
            self.card.set_valign(Align::Fill);
            self.card.set_margin_start(0);
            self.card.set_margin_end(0);
            self.card.set_margin_top(0);
            self.card.set_margin_bottom(0);
            self.card.set_size_request(-1, -1);
            self.card.set_hexpand(true);
            self.card.set_vexpand(true);
            self.handle.set_visible(false);
            self.video.add_css_class("trailer-video-fullscreen");
            self.video.set_size_request(-1, -1);
            self.video.set_vexpand(true);
            self.fullscreen_btn
                .set_icon_name("view-restore-symbolic");
            self.fullscreen_btn.set_tooltip_text(Some(&t("ملء الشاشة")));
        } else {
            self.card.remove_css_class("trailer-sheet-fullscreen");
            self.card.add_css_class("trailer-sheet");
            self.card.set_halign(Align::Center);
            self.card.set_valign(Align::End);
            self.card.set_margin_start(16);
            self.card.set_margin_end(16);
            self.card.set_margin_top(0);
            self.card.set_margin_bottom(14);
            self.card.set_size_request(crate::gtk_ui::px(780), -1);
            self.card.set_vexpand(false);
            self.handle.set_visible(true);
            self.video.remove_css_class("trailer-video-fullscreen");
            self.video.set_size_request(-1, crate::gtk_ui::px(410));
            self.video.set_vexpand(false);
            self.fullscreen_btn
                .set_icon_name("view-fullscreen-symbolic");
            self.fullscreen_btn.set_tooltip_text(Some(&t("ملء الشاشة")));
        }
    }

    fn attach(&self, area: &GLArea, mut pending: Pending) {
        if let Some(error) = area.error() {
            eprintln!("[gtk4] trailer GL area error: {error}");
            self.show_error(&t("تعذّر تشغيل التريلر"));
            return;
        }
        let _ = area.make_current();
        let glow_context = unsafe {
            glow::Context::from_loader_function(|name| {
                gl_loader::get_proc_address(name) as *const _
            })
        };
        *self.gl.borrow_mut() = Some(glow_context);
        match MpvGlContext::new(&pending.lib, pending.handle, gl_loader::get_proc_address) {
            Ok(mut context) => {
                let flag = self.needs_render.clone();
                context.set_update_callback(move || flag.store(true, Ordering::Release));
                *self.gl_ctx.borrow_mut() = Some(context);
                area.queue_render();
                if let Some(on_ready) = pending.on_ready.take() {
                    on_ready();
                }
            }
            Err(error) => {
                eprintln!("[gtk4] trailer mpv render context failed: {error}");
                self.show_error(&t("تعذّر تشغيل التريلر"));
            }
        }
    }

    fn stop_session(&self) {
        if self.area.is_realized() {
            let _ = self.area.make_current();
        }
        *self.gl_ctx.borrow_mut() = None;
        *self.gl.borrow_mut() = None;
        self.pending.borrow_mut().take();
        if let Some(session) = self.session.borrow_mut().take() {
            session.shutdown();
        }
        self.lib.borrow_mut().take();
        self.handle_ptr.borrow_mut().take();
        self.snapshots.borrow_mut().take();
    }

    fn command(&self, command: PlayerCommand) {
        if let Some(session) = self.session.borrow().as_ref() {
            session.send(command);
        }
    }
}

fn snapshot_sink(receiver: &Rc<RefCell<Option<mpsc::Receiver<PlayerSnapshot>>>>) -> SnapshotSink {
    let (tx, rx) = mpsc::channel();
    *receiver.borrow_mut() = Some(rx);
    Arc::new(move |snapshot: &PlayerSnapshot| {
        let _ = tx.send(snapshot.clone());
    })
}

fn format_time(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}
