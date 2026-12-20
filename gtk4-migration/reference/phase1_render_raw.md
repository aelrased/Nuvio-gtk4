# المرحلة الأولى (المحدّثة): تهيئة واجهة GTK4 الأصلية ومشغل الفيديو (OpenGL Render Context) في NuvioAstra

هذا المستند موجه لأداة **OpenCode** لتنفيذ المرحلة الأولى من استبدال طبقة العرض في `apps/nuvio-desktop` بواجهة **GTK4 أصلية (Native)** على نظام Linux، مع التوافق الكامل مع الوحدات المحدّثة في المستودع (`audio_sync.rs`, `debrid.rs`, `discord.rs`, `mdblist.rs`, `playlists.rs`, `simkl.rs`, `tmdb.rs`, `sources.rs`).

---

## الأهداف الهندسية للمرحلة 1
1. استبدال أسلوب تضمين الفيديو القديم (`wid` + `XShape`) في Linux برسم OpenGL أصلي عبر `mpv_render_context` داخل `gtk4::GLArea` لدعم **Wayland و X11** بسلاسة تامة.
2. فصل طبقة التصفح المعتمة (`#0d0e12`) عن طبقة المشغل باستخدام `gtk4::Stack` لمنع تسرب الشفافية لصفحات التطبيق عند إغلاق الفيديو.
3. بناء واجهة المشغل الكامل (`FullPlayerWidget`) باستخدام `gtk4::Overlay` و `gtk4::Revealer` بنفس الهوية البصرية لتطبيق NuvioAstra، مع دعم قوائم الصوت، الترجمة، المزامنة الصوتية (`audio_sync`)، وفلاتر تحسين الصورة (`Anime4K`).

---

## الخطوة 1: تحديث ملفات `Cargo.toml`

### 1.1 تعديل `crates/nuvio-player/Cargo.toml`
تأكد من وجود `libloading = "0.8"` تحت الاعتماديات الخاصة بنظام Linux:
```toml
[target.'cfg(target_os = "linux")'.dependencies]
x11 = { version = "2.21", features = ["xlib"] }
libloading = "0.8"
```

### 1.2 تعديل `apps/nuvio-desktop/Cargo.toml`
أضف ميزة `gtk4-ui` والاعتماديات الخاصة بـ GTK4 و OpenGL (`epoxy` و `libc`) لنظام Linux (مع الإبقاء على `tauri` لنظام Windows أو عند عدم تفعيل الميزة):
```toml
[features]
default = []
gtk4-ui = ["dep:gtk4", "dep:gdk4", "dep:glib", "dep:gio", "dep:epoxy", "dep:libc"]

[target.'cfg(target_os = "linux")'.dependencies]
gtk4 = { version = "0.9", features = ["v4_12"], optional = true }
gdk4 = { version = "0.9", optional = true }
glib = { version = "0.20", optional = true }
gio = { version = "0.20", optional = true }
epoxy = { version = "0.1", optional = true }
libc = { version = "0.2", optional = true }
```

---

## الخطوة 2: إضافة جسر OpenGL في `crates/nuvio-player`

### 2.1 إنشاء الملف `crates/nuvio-player/src/render_gl.rs`
أنشئ هذا الملف لتوفير غلاف آمن لدوال `mpv/render_gl.h`:

```rust
//! OpenGL Render Context bridge for libmpv (used by GTK4 GLArea on Wayland & X11).

use crate::PlayerError;
use libloading::Library;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::ptr;

#[repr(C)]
struct MpvRenderParam {
    type_: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct MpvOpenGlInitParams {
    get_proc_address: Option<unsafe extern "C" fn(ctx: *mut c_void, name: *const c_char) -> *mut c_void>,
    get_proc_address_ctx: *mut c_void,
}

#[repr(C)]
struct MpvOpenGlFbo {
    fbo: c_int,
    w: c_int,
    h: c_int,
    internal_format: c_int,
}

const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
const MPV_RENDER_PARAM_OPENGL_INIT_PARAMS: c_int = 2;
const MPV_RENDER_PARAM_OPENGL_FBO: c_int = 3;
const MPV_RENDER_PARAM_FLIP_Y: c_int = 4;
const MPV_RENDER_PARAM_INVALID: c_int = 0;

type RenderContextCreateFn = unsafe extern "C" fn(res: *mut *mut c_void, mpv: *mut c_void, params: *mut MpvRenderParam) -> c_int;
type RenderContextSetUpdateCbFn = unsafe extern "C" fn(ctx: *mut c_void, callback: Option<unsafe extern "C" fn(*mut c_void)>, callback_ctx: *mut c_void);
type RenderContextUpdateFn = unsafe extern "C" fn(ctx: *mut c_void) -> u64;
type RenderContextRenderFn = unsafe extern "C" fn(ctx: *mut c_void, params: *mut MpvRenderParam) -> c_int;
type RenderContextFreeFn = unsafe extern "C" fn(ctx: *mut c_void);

pub struct MpvGlContext {
    ctx: *mut c_void,
    render_fn: RenderContextRenderFn,
    update_fn: RenderContextUpdateFn,
    free_fn: RenderContextFreeFn,
    _wakeup_box: Option<*mut Box<dyn Fn() + Send + Sync>>,
}

unsafe impl Send for MpvGlContext {}

unsafe extern "C" fn gl_get_proc_address(ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    let resolver = &*(ctx as *const Box<dyn Fn(&str) -> *mut c_void>);
    let name_str = CStr::from_ptr(name).to_string_lossy();
    resolver(&name_str)
}

unsafe extern "C" fn on_mpv_redraw(ctx: *mut c_void) {
    if !ctx.is_null() {
        let cb = &*(ctx as *const Box<dyn Fn() + Send + Sync>);
        cb();
    }
}

impl MpvGlContext {
    /// Creates an OpenGL render context from an initialized `mpv_handle` (must have `vo=libmpv`).
    pub fn new<F>(
        lib_path: &std::path::Path,
        mpv_handle: *mut c_void,
        get_proc_addr: F,
    ) -> Result<Self, PlayerError>
    where
        F: Fn(&str) -> *mut c_void + 'static,
    {
        unsafe {
            let lib = Library::new(lib_path).map_err(|e| PlayerError::Mpv(e.to_string()))?;
            let create: RenderContextCreateFn = *lib
                .get(b"mpv_render_context_create\0")
                .map_err(|e| PlayerError::Mpv(e.to_string()))?;
            let render_fn: RenderContextRenderFn = *lib
                .get(b"mpv_render_context_render\0")
                .map_err(|e| PlayerError::Mpv(e.to_string()))?;
            let update_fn: RenderContextUpdateFn = *lib
                .get(b"mpv_render_context_update\0")
                .map_err(|e| PlayerError::Mpv(e.to_string()))?;
            let free_fn: RenderContextFreeFn = *lib
                .get(b"mpv_render_context_free\0")
                .map_err(|e| PlayerError::Mpv(e.to_string()))?;

            std::mem::forget(lib);

            let api_type = CString::new("opengl").unwrap();
            let resolver_box: Box<Box<dyn Fn(&str) -> *mut c_void>> = Box::new(Box::new(get_proc_addr));
            let resolver_ptr = Box::into_raw(resolver_box) as *mut c_void;

            let mut init_params = MpvOpenGlInitParams {
                get_proc_address: Some(gl_get_proc_address),
                get_proc_address_ctx: resolver_ptr,
            };

            let mut params = [
                MpvRenderParam {
                    type_: MPV_RENDER_PARAM_API_TYPE,
                    data: api_type.as_ptr() as *mut c_void,
                },
                MpvRenderParam {
                    type_: MPV_RENDER_PARAM_OPENGL_INIT_PARAMS,
                    data: &mut init_params as *mut _ as *mut c_void,
                },
                MpvRenderParam {
                    type_: MPV_RENDER_PARAM_INVALID,
                    data: ptr::null_mut(),
                },
            ];

            let mut ctx: *mut c_void = ptr::null_mut();
            let err = create(&mut ctx, mpv_handle, params.as_mut_ptr());
            if err < 0 || ctx.is_null() {
                return Err(PlayerError::Mpv(format!("mpv_render_context_create failed: {err}")));
            }

            Ok(Self {
                ctx,
                render_fn,
                update_fn,
                free_fn,
                _wakeup_box: None,
            })
        }
    }

    pub fn set_update_callback<F>(&mut self, lib_path: &std::path::Path, callback: F) -> Result<(), PlayerError>
    where
        F: Fn() + Send + Sync + 'static,
    {
        unsafe {
            let lib = Library::new(lib_path).map_err(|e| PlayerError::Mpv(e.to_string()))?;
            let set_cb: RenderContextSetUpdateCbFn = *lib
                .get(b"mpv_render_context_set_update_callback\0")
                .map_err(|e| PlayerError::Mpv(e.to_string()))?;
            std::mem::forget(lib);

            let boxed: Box<Box<dyn Fn() + Send + Sync>> = Box::new(Box::new(callback));
            let raw = Box::into_raw(boxed);
            self._wakeup_box = Some(raw);
            set_cb(self.ctx, Some(on_mpv_redraw), raw as *mut c_void);
            Ok(())
        }
    }

    pub fn render(&self, fbo: i32, width: i32, height: i32) {
        unsafe {
            let _ = (self.update_fn)(self.ctx);
            let mut fbo_param = MpvOpenGlFbo {
                fbo,
                w: width,
                h: height,
                internal_format: 0,
            };
            let mut flip_y: c_int = 1;
            let mut params = [
                MpvRenderParam {
                    type_: MPV_RENDER_PARAM_OPENGL_FBO,
                    data: &mut fbo_param as *mut _ as *mut c_void,
                },
                MpvRenderParam {
                    type_: MPV_RENDER_PARAM_FLIP_Y,
                    data: &mut flip_y as *mut _ as *mut c_void,
                },
                MpvRenderParam {
                    type_: MPV_RENDER_PARAM_INVALID,
                    data: ptr::null_mut(),
                },
            ];
            (self.render_fn)(self.ctx, params.as_mut_ptr());
        }
    }
}

impl Drop for MpvGlContext {
    fn drop(&mut self) {
        unsafe {
            if !self.ctx.is_null() {
                (self.free_fn)(self.ctx);
                self.ctx = ptr::null_mut();
            }
            if let Some(raw) = self._wakeup_box.take() {
                drop(Box::from_raw(raw));
            }
        }
    }
}
```

### 2.2 تحديث `crates/nuvio-player/src/lib.rs` و `mpv.rs` و `linux.rs`
1. في `crates/nuvio-player/src/lib.rs`: أضف تصدير الوحدة الجديدة:
   ```rust
   #[cfg(target_os = "linux")]
   pub mod render_gl;
   ```
2. في `crates/nuvio-player/src/mpv.rs`: أضف دالة لإرجاع المؤشر الخام `mpv_handle`:
   ```rust
   pub fn raw_handle(&self) -> *mut std::ffi::c_void {
       self.handle.cast()
   }
   ```
3. في `crates/nuvio-player/src/linux.rs`:
   * أضف دالة `open_headless(api: Arc<MpvApi>, session: u64, request: &LoadRequest, sink: SnapshotSink) -> Result<Self, PlayerError>` تهيئ `mpv` بخيار `vo = "libmpv"` (بدلاً من `vo = "gpu"` و `wid`) وتُرجع `Player` بدون إنشاء نافذة X11 فرعية.
   * أضف دالة `pub fn raw_mpv_handle(&self) -> *mut std::ffi::c_void { self.mpv().raw_handle() }`.

---

## الخطوة 3: إنشاء ملفات واجهة GTK4 في `apps/nuvio-desktop/src/gtk_ui/`

### 3.1 إنشاء `apps/nuvio-desktop/src/gtk_ui/style.css`
```css
/* Nuvio Astra Native GTK4 Theme */

window, .app-root {
    background-color: #0d0e12;
    color: #f1f2f5;
    font-family: "Segoe UI", "Inter", system-ui, sans-serif;
    font-size: 14px;
}

.sidebar {
    background-color: #0b111c;
    border-right: 1px solid rgba(255, 255, 255, 0.06);
    padding: 16px 10px;
}

.nav-item {
    background: transparent;
    border: none;
    border-radius: 10px;
    padding: 10px 14px;
    color: #7f8aa0;
    box-shadow: none;
    transition: all 150ms ease;
}

.nav-item:hover {
    background-color: rgba(255, 255, 255, 0.04);
    color: #c9d3e3;
}

.nav-item.active {
    background-color: rgba(47, 231, 242, 0.08);
    color: #2fe7f2;
    border-left: 3px solid #2fe7f2;
}

button.primary {
    background-color: #3d7bfd;
    color: #ffffff;
    border: none;
    border-radius: 10px;
    padding: 10px 18px;
    font-weight: 600;
}

button.primary:hover {
    background-color: #528bff;
}

button.round-icon {
    background-color: rgba(28, 31, 39, 0.85);
    border: 1px solid rgba(255, 255, 255, 0.14);
    border-radius: 999px;
    color: #f1f2f5;
    min-width: 38px;
    min-height: 38px;
    padding: 0;
}

button.round-icon:hover {
    background-color: rgba(47, 231, 242, 0.2);
    border-color: rgba(47, 231, 242, 0.6);
}

.player-container {
    background-color: #000000;
}

.player-top-bar {
    background-image: linear-gradient(to bottom, rgba(0, 0, 0, 0.82), rgba(0, 0, 0, 0.35) 60%, transparent);
    padding: 18px 24px 36px 24px;
}

.player-title {
    font-size: 18px;
    font-weight: 600;
    color: #ffffff;
    text-shadow: 0 2px 6px rgba(0, 0, 0, 0.7);
}

.player-controls-bar {
    background-image: linear-gradient(to top, rgba(2, 6, 12, 0.94), rgba(2, 6, 12, 0.65) 55%, transparent);
    padding: 28px 20px 14px 20px;
}

.pc-btn {
    background-color: rgba(22, 30, 44, 0.65);
    border: 1px solid rgba(255, 255, 255, 0.18);
    border-radius: 10px;
    color: #f0fbff;
    min-height: 38px;
    min-width: 38px;
    padding: 0 10px;
    box-shadow: 0 4px 16px rgba(0, 0, 0, 0.35);
}

.pc-btn:hover {
    background-color: rgba(47, 231, 242, 0.16);
    border-color: rgba(47, 231, 242, 0.65);
}

.pc-play {
    min-width: 46px;
    border-color: rgba(47, 231, 242, 0.65);
    background-color: rgba(47, 231, 242, 0.14);
}

.pc-panel {
    background-color: rgba(22, 30, 44, 0.65);
    border: 1px solid rgba(255, 255, 255, 0.18);
    border-radius: 12px;
    padding: 4px 10px;
}

.time-label {
    font-variant-numeric: tabular-nums;
    font-size: 13px;
    color: #e6fbfd;
    margin: 0 6px;
}

.timeline-scale trough {
    background-color: rgba(255, 255, 255, 0.18);
    min-height: 5px;
    border-radius: 4px;
}

.timeline-scale highlight {
    background-color: #2fe7f2;
    border-radius: 4px;
}

.timeline-scale slider {
    background-color: #eaffff;
    border: 2px solid #2fe7f2;
    border-radius: 50%;
    min-width: 14px;
    min-height: 14px;
    margin: -5px 0;
}

.volume-scale trough {
    background-color: rgba(255, 255, 255, 0.22);
    min-height: 4px;
    border-radius: 4px;
}

.volume-scale highlight {
    background-color: #2fe7f2;
    border-radius: 4px;
}

.volume-scale slider {
    background-color: #ffffff;
    border-radius: 50%;
    min-width: 12px;
    min-height: 12px;
    margin: -4px 0;
}

popover.player-popover contents {
    background-color: rgba(10, 13, 20, 0.96);
    border: 1px solid rgba(47, 231, 242, 0.3);
    border-radius: 12px;
    color: #e6fbfd;
    padding: 8px;
}
```

### 3.2 إنشاء `apps/nuvio-desktop/src/gtk_ui/player.rs`
```rust
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, EventControllerKey, EventControllerMotion, GLArea, Label,
    Orientation, Overlay, Popover, Revealer, RevealerTransitionType, Scale, ScrolledWindow,
};
use nuvio_player::render_gl::MpvGlContext;
use nuvio_player::{Enhancement, PlayerCommand, PlayerSnapshot};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

#[derive(Clone)]
pub struct FullPlayerWidget {
    pub root: Overlay,
    pub gl_area: GLArea,
    pub title_label: Label,
    pub play_btn: Button,
    pub timeline: Scale,
    pub time_label: Label,
    pub volume_scale: Scale,
    pub mute_btn: Button,
    pub sub_list_box: GtkBox,
    pub audio_list_box: GtkBox,
    gl_ctx: Rc<RefCell<Option<MpvGlContext>>>,
    seeking: Rc<Cell<bool>>,
    is_muted: Rc<Cell<bool>>,
    on_command: Rc<dyn Fn(PlayerCommand)>,
    on_close: Rc<dyn Fn()>,
}

impl FullPlayerWidget {
    pub fn new(
        on_command: impl Fn(PlayerCommand) + 'static,
        on_close: impl Fn() + 'static,
    ) -> Self {
        let on_command = Rc::new(on_command);
        let on_close = Rc::new(on_close);
        let gl_ctx: Rc<RefCell<Option<MpvGlContext>>> = Rc::new(RefCell::new(None));
        let seeking = Rc::new(Cell::new(false));
        let is_muted = Rc::new(Cell::new(false));

        let gl_area = GLArea::new();
        gl_area.set_hexpand(true);
        gl_area.set_vexpand(true);
        gl_area.set_auto_render(false);

        let gl_ctx_render = gl_ctx.clone();
        gl_area.connect_render(move |area, _context| {
            if let Some(ctx) = gl_ctx_render.borrow().as_ref() {
                let scale = area.scale_factor();
                let w = area.width() * scale;
                let h = area.height() * scale;
                let mut fbo: i32 = 0;
                unsafe {
                    epoxy::GetIntegerv(epoxy::DRAW_FRAMEBUFFER_BINDING, &mut fbo);
                }
                ctx.render(fbo, w, h);
            }
            glib::Propagation::Stop
        });

        let root = Overlay::new();
        root.add_css_class("player-container");
        root.set_child(Some(&gl_area));
        root.set_focusable(true);

        // Top Bar
        let top_bar = GtkBox::new(Orientation::Horizontal, 14);
        top_bar.add_css_class("player-top-bar");
        top_bar.set_valign(Align::Start);

        let back_btn = Button::from_icon_name("go-previous-symbolic");
        back_btn.add_css_class("round-icon");
        let close_cb = on_close.clone();
        back_btn.connect_clicked(move |_| close_cb());

        let title_label = Label::new(Some("Nuvio Astra"));
        title_label.add_css_class("player-title");
        title_label.set_halign(Align::Start);
        title_label.set_hexpand(true);

        top_bar.append(&back_btn);
        top_bar.append(&title_label);

        let top_revealer = Revealer::new();
        top_revealer.set_transition_type(RevealerTransitionType::Crossfade);
        top_revealer.set_transition_duration(200);
        top_revealer.set_reveal_child(true);
        top_revealer.set_valign(Align::Start);
        top_revealer.set_child(Some(&top_bar));
        root.add_overlay(&top_revealer);

        // Bottom Controls Bar
        let bottom_bar = GtkBox::new(Orientation::Vertical, 8);
        bottom_bar.add_css_class("player-controls-bar");
        bottom_bar.set_valign(Align::End);

        let timeline = Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 1.0);
        timeline.add_css_class("timeline-scale");
        timeline.set_draw_value(false);
        timeline.set_hexpand(true);

        let cmd_seek = on_command.clone();
        let seeking_flag = seeking.clone();
        timeline.connect_change_value(move |_scale, _scroll, val| {
            seeking_flag.set(true);
            cmd_seek(PlayerCommand::Seek {
                seconds: val.max(0.0),
                relative: false,
            });
            glib::Propagation::Proceed
        });

        bottom_bar.append(&timeline);

        let controls_row = GtkBox::new(Orientation::Horizontal, 8);

        let play_btn = Button::from_icon_name("media-playback-pause-symbolic");
        play_btn.add_css_class("pc-btn");
        play_btn.add_css_class("pc-play");
        let cmd_play = on_command.clone();
        play_btn.connect_clicked(move |_| cmd_play(PlayerCommand::TogglePause));

        let rew_btn = Button::with_label("-10s");
        rew_btn.add_css_class("pc-btn");
        let cmd_rew = on_command.clone();
        rew_btn.connect_clicked(move |_| {
            cmd_rew(PlayerCommand::Seek {
                seconds: -10.0,
                relative: true,
            })
        });

        let fwd_btn = Button::with_label("+10s");
        fwd_btn.add_css_class("pc-btn");
        let cmd_fwd = on_command.clone();
        fwd_btn.connect_clicked(move |_| {
            cmd_fwd(PlayerCommand::Seek {
                seconds: 10.0,
                relative: true,
            })
        });

        let time_label = Label::new(Some("00:00 / 00:00"));
        time_label.add_css_class("time-label");

        let spacer = GtkBox::new(Orientation::Horizontal, 0);
        spacer.set_hexpand(true);

        let right_panel = GtkBox::new(Orientation::Horizontal, 8);
        right_panel.add_css_class("pc-panel");

        let mute_btn = Button::from_icon_name("audio-volume-high-symbolic");
        mute_btn.add_css_class("pc-btn");
        let cmd_mute = on_command.clone();
        let muted_flag = is_muted.clone();
        mute_btn.connect_clicked(move |_| {
            let next = !muted_flag.get();
            muted_flag.set(next);
            cmd_mute(PlayerCommand::SetMute { mute: next });
        });

        let volume_scale = Scale::with_range(Orientation::Horizontal, 0.0, 150.0, 5.0);
        volume_scale.add_css_class("volume-scale");
        volume_scale.set_width_request(85);
        volume_scale.set_draw_value(false);
        volume_scale.set_value(100.0);
        let cmd_vol = on_command.clone();
        volume_scale.connect_value_changed(move |s| {
            cmd_vol(PlayerCommand::SetVolume { volume: s.value() });
        });

        // Audio Tracks Popover
        let audio_btn = Button::from_icon_name("audio-speakers-symbolic");
        audio_btn.add_css_class("pc-btn");
        let audio_popover = Popover::new();
        audio_popover.add_css_class("player-popover");
        audio_popover.set_parent(&audio_btn);
        let audio_list_box = GtkBox::new(Orientation::Vertical, 4);
        let audio_scroll = ScrolledWindow::builder()
            .min_content_width(240)
            .max_content_height(260)
            .child(&audio_list_box)
            .build();
        audio_popover.set_child(Some(&audio_scroll));
        let ap_clone = audio_popover.clone();
        audio_btn.connect_clicked(move |_| ap_clone.popup());

        // Subtitles Popover
        let sub_btn = Button::from_icon_name("media-view-subtitles-symbolic");
        sub_btn.add_css_class("pc-btn");
        let sub_popover = Popover::new();
        sub_popover.add_css_class("player-popover");
        sub_popover.set_parent(&sub_btn);
        let sub_list_box = GtkBox::new(Orientation::Vertical, 4);
        let sub_scroll = ScrolledWindow::builder()
            .min_content_width(260)
            .max_content_height(280)
            .child(&sub_list_box)
            .build();
        sub_popover.set_child(Some(&sub_scroll));
        let sp_clone = sub_popover.clone();
        sub_btn.connect_clicked(move |_| sp_clone.popup());

        // Image Enhancement (Anime4K) Popover
        let enh_btn = Button::from_icon_name("applications-graphics-symbolic");
        enh_btn.add_css_class("pc-btn");
        let enh_popover = Popover::new();
        enh_popover.add_css_class("player-popover");
        enh_popover.set_parent(&enh_btn);
        let enh_box = GtkBox::new(Orientation::Vertical, 4);
        for (label, mode) in [
            ("إيقاف التحسين", Enhancement::Off),
            ("تحسين الأفلام", Enhancement::Movies),
            ("Anime4K (سريع)", Enhancement::AnimeFast),
            ("Anime4K (جودة عالية)", Enhancement::AnimeQuality),
        ] {
            let b = Button::with_label(label);
            b.add_css_class("pc-btn");
            let cmd_e = on_command.clone();
            let pop_e = enh_popover.clone();
            b.connect_clicked(move |_| {
                cmd_e(PlayerCommand::SetEnhancement { enhancement: mode });
                pop_e.popdown();
            });
            enh_box.append(&b);
        }
        enh_popover.set_child(Some(&enh_box));
        let ep_clone = enh_popover.clone();
        enh_btn.connect_clicked(move |_| ep_clone.popup());

        // Fullscreen Button
        let fs_btn = Button::from_icon_name("view-fullscreen-symbolic");
        fs_btn.add_css_class("pc-btn");
        let root_fs = root.clone();
        fs_btn.connect_clicked(move |_| {
            if let Some(win) = root_fs.root().and_then(|r| r.downcast::<gtk4::Window>().ok()) {
                if win.is_fullscreen() {
                    win.unfullscreen();
                } else {
                    win.fullscreen();
                }
            }
        });

        right_panel.append(&mute_btn);
        right_panel.append(&volume_scale);
        right_panel.append(&audio_btn);
        right_panel.append(&sub_btn);
        right_panel.append(&enh_btn);
        right_panel.append(&fs_btn);

        controls_row.append(&play_btn);
        controls_row.append(&rew_btn);
        controls_row.append(&fwd_btn);
        controls_row.append(&time_label);
        controls_row.append(&spacer);
        controls_row.append(&right_panel);
        bottom_bar.append(&controls_row);

        let bottom_revealer = Revealer::new();
        bottom_revealer.set_transition_type(RevealerTransitionType::Crossfade);
        bottom_revealer.set_transition_duration(200);
        bottom_revealer.set_reveal_child(true);
        bottom_revealer.set_valign(Align::End);
        bottom_revealer.set_child(Some(&bottom_bar));
        root.add_overlay(&bottom_revealer);

        // Auto-hide controls and cursor after 3s idle
        let hide_timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
        let motion = EventControllerMotion::new();
        let top_rev_m = top_revealer.clone();
        let bot_rev_m = bottom_revealer.clone();
        let root_m = root.clone();
        let timer_m = hide_timer.clone();
        motion.connect_motion(move |_, _, _| {
            top_rev_m.set_reveal_child(true);
            bot_rev_m.set_reveal_child(true);
            root_m.set_cursor_from_name(Some("default"));

            if let Some(id) = timer_m.borrow_mut().take() {
                id.remove();
            }
            let top_c = top_rev_m.clone();
            let bot_c = bot_rev_m.clone();
            let root_c = root_m.clone();
            let timer_c = timer_m.clone();
            let id = glib::timeout_add_local_once(Duration::from_secs(3), move || {
                top_c.set_reveal_child(false);
                bot_c.set_reveal_child(false);
                root_c.set_cursor_from_name(Some("none"));
                *timer_c.borrow_mut() = None;
            });
            *timer_m.borrow_mut() = Some(id);
        });
        root.add_controller(motion);

        // Keyboard shortcuts
        let key_ctrl = EventControllerKey::new();
        let cmd_key = on_command.clone();
        let close_key = on_close.clone();
        let root_key = root.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, _| match key {
            gdk4::Key::space | gdk4::Key::k | gdk4::Key::K => {
                cmd_key(PlayerCommand::TogglePause);
                glib::Propagation::Stop
            }
            gdk4::Key::Left => {
                cmd_key(PlayerCommand::Seek { seconds: -10.0, relative: true });
                glib::Propagation::Stop
            }
            gdk4::Key::Right => {
                cmd_key(PlayerCommand::Seek { seconds: 10.0, relative: true });
                glib::Propagation::Stop
            }
            gdk4::Key::Escape => {
                close_key();
                glib::Propagation::Stop
            }
            gdk4::Key::f | gdk4::Key::F => {
                if let Some(win) = root_key.root().and_then(|r| r.downcast::<gtk4::Window>().ok()) {
                    if win.is_fullscreen() { win.unfullscreen(); } else { win.fullscreen(); }
                }
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        });
        root.add_controller(key_ctrl);

        Self {
            root,
            gl_area,
            title_label,
            play_btn,
            timeline,
            time_label,
            volume_scale,
            mute_btn,
            sub_list_box,
            audio_list_box,
            gl_ctx,
            seeking,
            is_muted,
            on_command,
            on_close,
        }
    }

    pub fn attach_mpv_gl(&self, lib_path: &std::path::Path, mpv_handle: *mut std::ffi::c_void) {
        self.gl_area.make_current();
        if let Ok(mut ctx) = MpvGlContext::new(lib_path, mpv_handle, |name| {
            epoxy::get_proc_addr(name) as *mut std::ffi::c_void
        }) {
            let area_weak = self.gl_area.downgrade();
            let _ = ctx.set_update_callback(lib_path, move || {
                let area_weak = area_weak.clone();
                glib::idle_add_once(move || {
                    if let Some(area) = area_weak.upgrade() {
                        area.queue_render();
                    }
                });
            });
            *self.gl_ctx.borrow_mut() = Some(ctx);
        }
    }

    pub fn detach_mpv_gl(&self) {
        self.gl_area.make_current();
        *self.gl_ctx.borrow_mut() = None;
    }

    pub fn update_snapshot(&self, snap: &PlayerSnapshot) {
        self.play_btn.set_icon_name(if snap.paused {
            "media-playback-start-symbolic"
        } else {
            "media-playback-pause-symbolic"
        });

        if snap.duration > 0.0 {
            self.timeline.set_range(0.0, snap.duration);
            if !self.seeking.get() {
                self.timeline.set_value(snap.time_pos);
            }
            self.seeking.set(false);
        }

        self.time_label.set_text(&format!(
            "{} / {}",
            format_time(snap.time_pos),
            format_time(snap.duration)
        ));

        self.is_muted.set(snap.mute);
        self.mute_btn.set_icon_name(if snap.mute || snap.volume == 0.0 {
            "audio-volume-muted-symbolic"
        } else {
            "audio-volume-high-symbolic"
        });
    }
}

fn format_time(secs: f64) -> String {
    let total = secs.max(0.0) as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}
```

### 3.3 إنشاء `apps/nuvio-desktop/src/gtk_ui/mod.rs`
```rust
pub mod player;

use gtk4::prelude::*;
use gtk4::{
    Application, ApplicationWindow, Box as GtkBox, Button, CssProvider, Label, Orientation,
    Stack, StackTransitionType,
};
use nuvio_player::PlayerCommand;
use player::FullPlayerWidget;

pub fn launch_gtk_app() {
    epoxy::load_with(|name| unsafe {
        let c_name = std::ffi::CString::new(name).unwrap();
        libc::dlsym(libc::RTLD_DEFAULT, c_name.as_ptr())
    });

    let app = Application::builder()
        .application_id("com.nuvio.astra")
        .build();

    app.connect_activate(|app| {
        let provider = CssProvider::new();
        provider.load_from_data(include_str!("style.css"));
        gtk4::style_context_add_provider_for_display(
            &gdk4::Display::default().expect("Could not connect to a display"),
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );

        let window = ApplicationWindow::builder()
            .application(app)
            .title("Nuvio Astra")
            .default_width(1280)
            .default_height(760)
            .build();
        window.add_css_class("app-root");

        // Stack رئيسي يمنع تسرب الشفافية لباقي الصفحات بعد إغلاق المشغل
        let root_stack = Stack::new();
        root_stack.set_transition_type(StackTransitionType::Crossfade);
        root_stack.set_transition_duration(180);

        // الصفحة 1: واجهة التطبيق الرئيسية (Shell)
        let shell_box = GtkBox::new(Orientation::Horizontal, 0);

        let sidebar = GtkBox::new(Orientation::Vertical, 6);
        sidebar.add_css_class("sidebar");
        sidebar.set_width_request(84);

        let btn_home = Button::from_icon_name("go-home-symbolic");
        btn_home.add_css_class("nav-item");
        btn_home.add_css_class("active");

        let btn_search = Button::from_icon_name("system-search-symbolic");
        btn_search.add_css_class("nav-item");

        let btn_discover = Button::from_icon_name("compass-symbolic");
        btn_discover.add_css_class("nav-item");

        let btn_library = Button::from_icon_name("folder-videos-symbolic");
        btn_library.add_css_class("nav-item");

        let btn_livetv = Button::from_icon_name("tv-symbolic");
        btn_livetv.add_css_class("nav-item");

        let spacer = GtkBox::new(Orientation::Vertical, 0);
        spacer.set_vexpand(true);

        let btn_settings = Button::from_icon_name("emblem-system-symbolic");
        btn_settings.add_css_class("nav-item");

        sidebar.append(&btn_home);
        sidebar.append(&btn_search);
        sidebar.append(&btn_discover);
        sidebar.append(&btn_library);
        sidebar.append(&btn_livetv);
        sidebar.append(&spacer);
        sidebar.append(&btn_settings);

        let content_area = GtkBox::new(Orientation::Vertical, 16);
        content_area.set_hexpand(true);
        content_area.set_valign(gtk4::Align::Center);
        content_area.set_halign(gtk4::Align::Center);

        let welcome = Label::new(Some("Nuvio Astra — GTK4 Native Shell (Updated)"));
        let test_play_btn = Button::with_label("اختبار فتح المشغل (FullPlayer)");
        test_play_btn.add_css_class("primary");

        content_area.append(&welcome);
        content_area.append(&test_play_btn);

        shell_box.append(&sidebar);
        shell_box.append(&content_area);

        root_stack.add_named(&shell_box, Some("shell"));

        // الصفحة 2: المشغل الكامل
        let stack_for_close = root_stack.clone();
        let player_widget = FullPlayerWidget::new(
            move |cmd: PlayerCommand| {
                println!("[GTK4 Player Command]: {:?}", cmd);
            },
            move || {
                stack_for_close.set_visible_child_name("shell");
            },
        );
        root_stack.add_named(&player_widget.root, Some("player"));

        let stack_for_open = root_stack.clone();
        let player_focus = player_widget.root.clone();
        test_play_btn.connect_clicked(move |_| {
            stack_for_open.set_visible_child_name("player");
            player_focus.grab_focus();
        });

        window.set_child(Some(&root_stack));
        window.present();
    });

    app.run();
}
```

### 3.4 ربط نقطة الدخول في `apps/nuvio-desktop/src/main.rs`
في أعلى `apps/nuvio-desktop/src/main.rs` أضف:
```rust
#[cfg(all(target_os = "linux", feature = "gtk4-ui"))]
mod gtk_ui;
```
وفي بداية دالة `fn main()` أضف التوجيه الشرطي لتشغيل واجهة GTK4 عند تفعيل الميزة:
```rust
#[cfg(all(target_os = "linux", feature = "gtk4-ui"))]
{
    gtk_ui::launch_gtk_app();
    return;
}
```

---

## أمر التشغيل والاختبار
```bash
cargo run -p nuvio-desktop --features gtk4-ui
```