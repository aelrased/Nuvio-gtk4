//! OpenGL render-context bridge for libmpv (Wayland & X11).
//!
//! Lifecycle contract:
//!   1. `mpv_initialize()` already returned Ok.
//!   2. Create this context while the target GL context is current.
//!   3. Only then call `Player::load()`.
//!   4. Drop this context (GL current) BEFORE the mpv core is destroyed.

use crate::PlayerError;
use libloading::Library;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::Path;
use std::ptr;

#[repr(C)]
pub struct MpvRenderParam {
    pub type_: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
struct MpvOpenGlInitParams {
    get_proc_address:
        Option<unsafe extern "C" fn(ctx: *mut c_void, name: *const c_char) -> *mut c_void>,
    get_proc_address_ctx: *mut c_void,
}

#[repr(C)]
struct MpvOpenGlFbo {
    fbo: c_int,
    w: c_int,
    h: c_int,
    internal_format: c_int,
}

const MPV_RENDER_PARAM_INVALID: c_int = 0;
const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
const MPV_RENDER_PARAM_OPENGL_INIT_PARAMS: c_int = 2;
const MPV_RENDER_PARAM_OPENGL_FBO: c_int = 3;
const MPV_RENDER_PARAM_FLIP_Y: c_int = 4;
const MPV_RENDER_PARAM_ADVANCED_CONTROL: c_int = 10;
const MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME: c_int = 12;

type CreateFn = unsafe extern "C" fn(*mut *mut c_void, *mut c_void, *mut MpvRenderParam) -> c_int;
type SetUpdateCbFn =
    unsafe extern "C" fn(*mut c_void, Option<unsafe extern "C" fn(*mut c_void)>, *mut c_void);
type UpdateFn = unsafe extern "C" fn(*mut c_void) -> u64;
type RenderFn = unsafe extern "C" fn(*mut c_void, *mut MpvRenderParam) -> c_int;
type ReportSwapFn = unsafe extern "C" fn(*mut c_void);
type FreeFn = unsafe extern "C" fn(*mut c_void);

struct ProcResolver(Box<dyn Fn(&str) -> *mut c_void + Send + Sync>);
struct Wakeup(Box<dyn Fn() + Send + Sync>);

unsafe extern "C" fn resolve_proc(ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    if ctx.is_null() || name.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: ctx is the ProcResolver allocated in `new`.
    let resolver = unsafe { &*(ctx as *const ProcResolver) };
    let name = unsafe { CStr::from_ptr(name) }.to_string_lossy();
    (resolver.0)(&name)
}

unsafe extern "C" fn update_trampoline(ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    // SAFETY: ctx is the Wakeup allocated in `set_update_callback`.
    let wakeup = unsafe { &*(ctx as *const Wakeup) };
    (wakeup.0)();
}

/// Not `Send`: create, render and drop it on the GL/GTK main thread only.
pub struct MpvGlContext {
    ctx: *mut c_void,
    _lib: Library,
    update_fn: UpdateFn,
    render_fn: RenderFn,
    report_swap_fn: ReportSwapFn,
    set_update_cb: SetUpdateCbFn,
    free_fn: FreeFn,
    resolver: *mut ProcResolver,
    wakeup: *mut Wakeup,
}

impl MpvGlContext {
    /// Creates the render context. The caller must have made its GL context current.
    pub fn new<F>(
        lib_path: &Path,
        mpv_handle: *mut c_void,
        get_proc_address: F,
    ) -> Result<Self, PlayerError>
    where
        F: Fn(&str) -> *mut c_void + Send + Sync + 'static,
    {
        if mpv_handle.is_null() {
            return Err(PlayerError::InvalidArgument("null mpv handle".into()));
        }

        // SAFETY: loading the same libmpv the player already loaded is safe.
        let lib = unsafe { Library::new(lib_path) }
            .map_err(|e| PlayerError::Library(format!("render: cannot load libmpv: {e}")))?;

        // SAFETY: signatures match include/mpv/render.h.
        let create: CreateFn = unsafe {
            *lib.get(b"mpv_render_context_create\0")
                .map_err(|e| PlayerError::Library(format!("missing mpv_render_context_create: {e}")))?
        };
        let update_fn: UpdateFn = unsafe {
            *lib.get(b"mpv_render_context_update\0")
                .map_err(|e| PlayerError::Library(format!("missing mpv_render_context_update: {e}")))?
        };
        let render_fn: RenderFn = unsafe {
            *lib.get(b"mpv_render_context_render\0")
                .map_err(|e| PlayerError::Library(format!("missing mpv_render_context_render: {e}")))?
        };
        let report_swap_fn: ReportSwapFn = unsafe {
            *lib.get(b"mpv_render_context_report_swap\0")
                .map_err(|e| PlayerError::Library(format!("missing mpv_render_context_report_swap: {e}")))?
        };
        let set_update_cb: SetUpdateCbFn = unsafe {
            *lib.get(b"mpv_render_context_set_update_callback\0")
                .map_err(|e| PlayerError::Library(format!("missing update callback setter: {e}")))?
        };
        let free_fn: FreeFn = unsafe {
            *lib.get(b"mpv_render_context_free\0")
                .map_err(|e| PlayerError::Library(format!("missing mpv_render_context_free: {e}")))?
        };

        let api_type = CString::new("opengl").expect("static string");
        let resolver = Box::into_raw(Box::new(ProcResolver(Box::new(get_proc_address))));
        let mut init = MpvOpenGlInitParams {
            get_proc_address: Some(resolve_proc),
            get_proc_address_ctx: resolver.cast(),
        };
        let mut advanced: c_int = 0; // enabled only after the threading rules are proven

        let mut params = [
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_API_TYPE,
                data: api_type.as_ptr() as *mut c_void,
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_OPENGL_INIT_PARAMS,
                data: (&mut init as *mut MpvOpenGlInitParams).cast(),
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_ADVANCED_CONTROL,
                data: (&mut advanced as *mut c_int).cast(),
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_INVALID,
                data: ptr::null_mut(),
            },
        ];

        let mut ctx: *mut c_void = ptr::null_mut();
        // SAFETY: valid handle, params alive for the call, GL context current.
        let code = unsafe { create(&mut ctx, mpv_handle, params.as_mut_ptr()) };
        if code < 0 || ctx.is_null() {
            // SAFETY: allocated above and never stored.
            unsafe { drop(Box::from_raw(resolver)) };
            return Err(PlayerError::Mpv(format!(
                "mpv_render_context_create failed: {code}"
            )));
        }

        Ok(Self {
            ctx,
            _lib: lib,
            update_fn,
            render_fn,
            report_swap_fn,
            set_update_cb,
            free_fn,
            resolver,
            wakeup: ptr::null_mut(),
        })
    }

    /// `callback` runs on an mpv thread: it must only set a flag / wake the main loop.
    pub fn set_update_callback<F>(&mut self, callback: F)
    where
        F: Fn() + Send + Sync + 'static,
    {
        if !self.wakeup.is_null() {
            // SAFETY: pointer came from Box::into_raw below.
            unsafe {
                (self.set_update_cb)(self.ctx, None, ptr::null_mut());
                drop(Box::from_raw(self.wakeup));
                self.wakeup = ptr::null_mut();
            }
        }
        let wakeup = Box::into_raw(Box::new(Wakeup(Box::new(callback))));
        // SAFETY: valid context; trampoline casts back to Wakeup.
        unsafe { (self.set_update_cb)(self.ctx, Some(update_trampoline), wakeup.cast()) };
        self.wakeup = wakeup;
    }

    /// Call on the GL thread after a wakeup.
    pub fn update(&self) -> u64 {
        // SAFETY: valid context.
        unsafe { (self.update_fn)(self.ctx) }
    }

    /// Renders into `fbo` (0 = default framebuffer) at physical pixel size.
    pub fn render(&self, fbo: i32, width: i32, height: i32) -> Result<(), PlayerError> {
        if self.ctx.is_null() || width <= 0 || height <= 0 {
            return Ok(());
        }
        let mut target = MpvOpenGlFbo {
            fbo,
            w: width,
            h: height,
            internal_format: 0,
        };
        let mut flip_y: c_int = std::env::var("NUVIO_GTK_FLIP_Y")
            .ok()
            .and_then(|value| value.parse::<c_int>().ok())
            .unwrap_or(1); // GTK4's GLArea texture is bottom-up
        let mut block_for_target_time: c_int = 0; // never block the GTK main loop
        let mut params = [
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_OPENGL_FBO,
                data: (&mut target as *mut MpvOpenGlFbo).cast(),
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_FLIP_Y,
                data: (&mut flip_y as *mut c_int).cast(),
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
                data: (&mut block_for_target_time as *mut c_int).cast(),
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_INVALID,
                data: ptr::null_mut(),
            },
        ];
        // SAFETY: same GL context/thread that created the context.
        let code = unsafe { (self.render_fn)(self.ctx, params.as_mut_ptr()) };
        if code < 0 {
            return Err(PlayerError::Mpv(format!(
                "mpv_render_context_render failed: {code}"
            )));
        }
        // SAFETY: valid context.
        unsafe { (self.report_swap_fn)(self.ctx) };
        Ok(())
    }
}

impl Drop for MpvGlContext {
    fn drop(&mut self) {
        if self.ctx.is_null() {
            return;
        }
        // SAFETY: clear the callback, free the context, then release our boxes.
        unsafe {
            (self.set_update_cb)(self.ctx, None, ptr::null_mut());
            if !self.wakeup.is_null() {
                drop(Box::from_raw(self.wakeup));
                self.wakeup = ptr::null_mut();
            }
            (self.free_fn)(self.ctx);
            self.ctx = ptr::null_mut();
            if !self.resolver.is_null() {
                drop(Box::from_raw(self.resolver));
                self.resolver = ptr::null_mut();
            }
        }
    }
}
