//! Small inline player for the Live TV preview pane: one GLArea driven by its own mpv core.
//!
//! Selecting a channel loads its stream here instead of immediately taking over the screen; the
//! full player stays a separate action from the channel's details pane.

use crate::gtk_ui::i18n::t;
use crate::gl_loader;
use crate::player_service::PlayerSession;
use glow::HasContext;
use gtk4::prelude::*;
use gtk4::{Align, Box as GtkBox, Button, GLArea, Label, Orientation, Overlay, Scale, Spinner};
use nuvio_app::AppCore;
use nuvio_player::render_gl::MpvGlContext;
use nuvio_player::{LoadRequest, PlayerCommand, PlayerSnapshot, ResizeMode, SnapshotSink};
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

struct Pending {
    lib: PathBuf,
    handle: *mut c_void,
    /// Same order as the main player: load only after the render context exists.
    on_ready: Option<Box<dyn FnOnce()>>,
}

#[derive(Clone)]
pub struct PreviewPlayer {
    pub root: GtkBox,
    area: GLArea,
    core: Arc<AppCore>,
    session: Rc<RefCell<Option<PlayerSession>>>,
    pending: Rc<RefCell<Option<Pending>>>,
    gl_ctx: Rc<RefCell<Option<MpvGlContext>>>,
    gl: Rc<RefCell<Option<glow::Context>>>,
    needs_render: Arc<AtomicBool>,
    snapshots: Rc<RefCell<Option<mpsc::Receiver<PlayerSnapshot>>>>,
    play_btn: Button,
    mute_btn: Button,
    fs_btn: Button,
    volume: Scale,
    status: Label,
    spinner: Spinner,
    url: Rc<RefCell<Option<String>>>,
    muted: Rc<Cell<bool>>,
    expanded: Cell<bool>,
    /// Hides the rest of the page and fullscreens the app window (one player only).
    on_expand: Rc<dyn Fn(bool)>,
    lib: Rc<RefCell<Option<PathBuf>>>,
    handle: Rc<RefCell<Option<*mut c_void>>>,
}

impl PreviewPlayer {
    pub fn new(core: Arc<AppCore>, on_expand: impl Fn(bool) + 'static) -> Self {
        let gl_ctx: Rc<RefCell<Option<MpvGlContext>>> = Rc::new(RefCell::new(None));
        let gl: Rc<RefCell<Option<glow::Context>>> = Rc::new(RefCell::new(None));
        let pending: Rc<RefCell<Option<Pending>>> = Rc::new(RefCell::new(None));
        let lib: Rc<RefCell<Option<PathBuf>>> = Rc::new(RefCell::new(None));
        let handle: Rc<RefCell<Option<*mut c_void>>> = Rc::new(RefCell::new(None));
        let needs_render = Arc::new(AtomicBool::new(false));
        let snapshots: Rc<RefCell<Option<mpsc::Receiver<PlayerSnapshot>>>> =
            Rc::new(RefCell::new(None));

        let area = GLArea::new();
        area.set_hexpand(true);
        area.set_vexpand(true);
        area.set_auto_render(false);
        area.set_has_depth_buffer(false);
        area.set_has_stencil_buffer(false);

        {
            let gl_ctx = gl_ctx.clone();
            let gl = gl.clone();
            let pending = pending.clone();
            let lib = lib.clone();
            let handle = handle.clone();
            let needs_render = needs_render.clone();
            area.connect_realize(move |area| {
                // A fullscreen reparent unrealizes and realizes the GLArea; rebuild the render
                // context from the stored mpv handle instead of losing the picture.
                let pending = pending.borrow_mut().take().or_else(|| {
                    Some(Pending {
                        lib: lib.borrow().clone()?,
                        handle: handle.borrow().clone()?,
                        on_ready: None,
                    })
                });
                if let Some(pending) = pending {
                    attach(area, &gl, &gl_ctx, &needs_render, pending);
                }
            });
        }
        {
            let gl_ctx = gl_ctx.clone();
            let gl = gl.clone();
            area.connect_unrealize(move |area| {
                let _ = area.make_current();
                *gl_ctx.borrow_mut() = None;
                *gl.borrow_mut() = None;
            });
        }
        {
            let gl = gl.clone();
            let gl_ctx = gl_ctx.clone();
            area.connect_render(move |area, _| {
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
            let area = area.clone();
            let needs_render = needs_render.clone();
            glib::timeout_add_local(Duration::from_millis(16), move || {
                if needs_render.swap(false, Ordering::AcqRel) && area.is_realized() {
                    area.queue_render();
                }
                glib::ControlFlow::Continue
            });
        }

        let spinner = Spinner::new();
        spinner.set_size_request(crate::gtk_ui::px(32), crate::gtk_ui::px(32));
        spinner.set_halign(Align::Center);
        spinner.set_valign(Align::Center);
        spinner.set_visible(false);
        let overlay = Overlay::new();
        overlay.set_vexpand(true);
        overlay.set_child(Some(&area));
        overlay.add_overlay(&spinner);

        let controls = GtkBox::new(Orientation::Horizontal, 8);
        controls.add_css_class("preview-controls");
        controls.set_margin_start(8);
        controls.set_margin_end(8);
        controls.set_margin_bottom(6);
        let play_btn = Button::from_icon_name("media-playback-start-symbolic");
        play_btn.add_css_class("pc-btn");
        play_btn.set_tooltip_text(Some(&t("تشغيل / إيقاف")));
        let mute_btn = Button::from_icon_name("audio-volume-high-symbolic");
        mute_btn.add_css_class("pc-btn");
        let volume = Scale::with_range(Orientation::Horizontal, 0.0, 150.0, 5.0);
        volume.set_draw_value(false);
        volume.set_width_request(crate::gtk_ui::px(90));
        volume.set_value(100.0);
        let spacer = GtkBox::new(Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        let fs_btn = Button::from_icon_name("view-fullscreen-symbolic");
        fs_btn.add_css_class("pc-btn");
        fs_btn.set_tooltip_text(Some(&t("ملء الشاشة")));
        controls.append(&play_btn);
        controls.append(&mute_btn);
        controls.append(&volume);
        controls.append(&spacer);
        controls.append(&fs_btn);

        let root = GtkBox::new(Orientation::Vertical, 0);
        root.add_css_class("preview-player");
        root.set_vexpand(true);
        root.append(&overlay);
        root.append(&controls);
        let status = Label::new(Some(&t("اختر قناة لعرضها هنا.")));
        status.add_css_class("muted");
        status.add_css_class("small");
        status.set_xalign(0.0);
        status.set_margin_start(10);
        status.set_margin_end(10);
        status.set_margin_bottom(6);
        status.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        root.append(&status);

        let player = Self {
            root,
            area: area.clone(),
            core,
            session: Rc::new(RefCell::new(None)),
            pending,
            gl_ctx,
            gl,
            needs_render,
            snapshots,
            play_btn: play_btn.clone(),
            mute_btn: mute_btn.clone(),
            fs_btn: fs_btn.clone(),
            volume: volume.clone(),
            status: status.clone(),
            spinner: spinner.clone(),
            url: Rc::new(RefCell::new(None)),
            muted: Rc::new(Cell::new(false)),
            expanded: Cell::new(false),
            on_expand: Rc::new(on_expand),
            lib: lib.clone(),
            handle: handle.clone(),
        };

        {
            let player = player.clone();
            play_btn.connect_clicked(move |_| {
                let paused = player
                    .last_snapshot()
                    .map(|snapshot| snapshot.paused)
                    .unwrap_or(true);
                player.command(PlayerCommand::SetPaused { paused: !paused });
                player.play_btn.set_icon_name(if paused {
                    "media-playback-pause-symbolic"
                } else {
                    "media-playback-start-symbolic"
                });
            });
        }
        {
            let player = player.clone();
            mute_btn.connect_clicked(move |_| {
                let next = !player.muted.get();
                player.muted.set(next);
                player.command(PlayerCommand::SetMute { mute: next });
                player.mute_btn.set_icon_name(if next {
                    "audio-volume-muted-symbolic"
                } else {
                    "audio-volume-high-symbolic"
                });
            });
        }
        {
            let player = player.clone();
            volume.connect_value_changed(move |scale| {
                player.command(PlayerCommand::SetVolume { volume: scale.value() });
            });
        }
        {
            let player = player.clone();
            fs_btn.connect_clicked(move |_| player.toggle_expand());
        }
        {
            // Clicking the picture enlarges it to the whole page; clicking again restores it.
            let player = player.clone();
            let click = gtk4::GestureClick::new();
            click.connect_pressed(move |_, _, _, _| player.toggle_expand());
            overlay.add_controller(click);
        }
        {
            let player = player.clone();
            glib::timeout_add_local(Duration::from_millis(100), move || {
                let latest = {
                    let mut latest = None;
                    if let Some(receiver) = player.snapshots.borrow().as_ref() {
                        while let Ok(snapshot) = receiver.try_recv() {
                            latest = Some(snapshot);
                        }
                    }
                    latest
                };
                if let Some(snapshot) = latest {
                    if let Some(error) = snapshot.error.as_deref() {
                        player.status.set_text(&crate::gtk_ui::i18n::localize(error));
                    }
                    player.play_btn.set_icon_name(if snapshot.paused {
                        "media-playback-start-symbolic"
                    } else {
                        "media-playback-pause-symbolic"
                    });
                    player.spinner.set_visible(snapshot.buffering && snapshot.loaded);
                    if player.spinner.is_visible() {
                        player.spinner.start();
                    } else {
                        player.spinner.stop();
                    }
                }
                glib::ControlFlow::Continue
            });
        }
        player
    }

    fn last_snapshot(&self) -> Option<PlayerSnapshot> {
        self.session
            .borrow()
            .as_ref()
            .map(|session| session.player().snapshot())
    }

    fn command(&self, command: PlayerCommand) {
        if let Some(session) = self.session.borrow().as_ref() {
            session.send(command);
        }
    }

    /// Opens (or reuses) the mpv core and loads this channel's stream in the small pane.
    pub fn play(&self, url: String, title: &str) {
        if url.trim().is_empty() {
            return;
        }
        *self.url.borrow_mut() = Some(url.clone());
        self.status.set_text(title);
        // Same video configuration as the main player (decoder, enhancement, motion...).
        let video = self
            .core
            .video
            .lock()
            .map(|config| config.clone())
            .unwrap_or_default();
        let request = LoadRequest {
            url: url.clone(),
            headers: Vec::new(),
            start_seconds: 0.0,
            paused: false,
            video,
            audio_url: None,
        };
        if self.session.borrow().is_some() {
            if let Some(session) = self.session.borrow().as_ref() {
                session.load(request);
                session.send(PlayerCommand::SetResizeMode { mode: ResizeMode::Fit });
            }
            return;
        }
        let Ok((api, lib)) = self.core.ensure_mpv_api() else {
            self.status.set_text(&t("تعذّر تهيئة مشغّل المعاينة."));
            return;
        };
        let sink = snapshot_sink(&self.snapshots);
        let session_id = self.core.next_session();
        let Ok(session) = PlayerSession::open(api, session_id, &request, sink) else {
            self.status.set_text(&t("تعذّر فتح مشغّل المعاينة."));
            return;
        };
        let handle = session.player().raw_mpv_handle();
        // Exactly like the main player: create the render context first, then load the stream.
        *self.lib.borrow_mut() = Some(lib.clone());
        *self.handle.borrow_mut() = Some(handle);
        *self.session.borrow_mut() = Some(session);
        let session_slot = self.session.clone();
        *self.pending.borrow_mut() = Some(Pending {
            lib,
            handle,
            on_ready: Some(Box::new(move || {
                if let Some(session) = session_slot.borrow().as_ref() {
                    session.load(request);
                    // Same fit mode the main player applies at startup.
                    session.send(PlayerCommand::SetResizeMode { mode: ResizeMode::Fit });
                }
            })),
        });
        if self.area.is_realized() {
            if let Some(pending) = self.pending.borrow_mut().take() {
                let gl = self.gl.clone();
                let gl_ctx = self.gl_ctx.clone();
                let needs_render = self.needs_render.clone();
                attach(&self.area, &gl, &gl_ctx, &needs_render, pending);
            }
        }
        self.play_btn.set_icon_name("media-playback-pause-symbolic");
    }

    fn toggle_expand(&self) {
        let next = !self.expanded.get();
        self.expanded.set(next);
        self.fs_btn.set_icon_name(if next {
            "view-restore-symbolic"
        } else {
            "view-fullscreen-symbolic"
        });
        (self.on_expand)(next);
    }

    /// Restores the normal three-pane layout if the picture was enlarged.
    pub fn collapse(&self) {
        if self.expanded.get() {
            self.toggle_expand();
        }
    }

    /// Pauses the preview when the page is left; the mpv core is kept for the next selection.
    pub fn pause(&self) {
        self.command(PlayerCommand::SetPaused { paused: true });
        self.play_btn.set_icon_name("media-playback-start-symbolic");
        self.spinner.set_visible(false);
    }

    /// Destroys the preview's mpv core so its audio cannot keep playing in the background.
    pub fn stop(&self) {
        self.collapse();
        // The render context must be dropped BEFORE the mpv core, or mpv aborts on free.
        if self.area.is_realized() {
            let _ = self.area.make_current();
        }
        *self.gl_ctx.borrow_mut() = None;
        *self.gl.borrow_mut() = None;
        self.pending.borrow_mut().take();
        if let Some(session) = self.session.borrow_mut().take() {
            session.shutdown();
        }
        *self.url.borrow_mut() = None;
        self.status.set_text(&t("اختر قناة لعرضها هنا."));
        self.play_btn.set_icon_name("media-playback-start-symbolic");
        self.spinner.set_visible(false);
    }

    pub fn has_stream(&self) -> bool {
        self.url.borrow().is_some()
    }
}

fn snapshot_sink(receiver: &Rc<RefCell<Option<mpsc::Receiver<PlayerSnapshot>>>>) -> SnapshotSink {
    let (tx, rx) = mpsc::channel();
    *receiver.borrow_mut() = Some(rx);
    Arc::new(move |snapshot: &PlayerSnapshot| {
        let _ = tx.send(snapshot.clone());
    })
}

fn attach(
    area: &GLArea,
    gl: &Rc<RefCell<Option<glow::Context>>>,
    gl_ctx: &Rc<RefCell<Option<MpvGlContext>>>,
    needs_render: &Arc<AtomicBool>,
    mut pending: Pending,
) {
    if let Some(error) = area.error() {
        eprintln!("[gtk4] preview GL area error: {error}");
        return;
    }
    let _ = area.make_current();
    let glow_context =
        unsafe { glow::Context::from_loader_function(|name| gl_loader::get_proc_address(name) as *const _) };
    *gl.borrow_mut() = Some(glow_context);
    match MpvGlContext::new(&pending.lib, pending.handle, gl_loader::get_proc_address) {
        Ok(mut context) => {
            let flag = needs_render.clone();
            context.set_update_callback(move || flag.store(true, Ordering::Release));
            *gl_ctx.borrow_mut() = Some(context);
            eprintln!("[gtk4] preview mpv render context ready");
            area.queue_render();
            if let Some(on_ready) = pending.on_ready.take() {
                on_ready();
            }
        }
        Err(error) => eprintln!("[gtk4] preview mpv render context failed: {error}"),
    }
}
