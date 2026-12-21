//! GL function lookup for GTK4's GLArea, without libepoxy.
//!
//! Linux: `eglGetProcAddress` covers Wayland/EGL and most X11 setups, `glXGetProcAddressARB`
//! covers GLX, and `dlsym(RTLD_DEFAULT)` covers core symbols exported by the driver.
//! Windows: `wglGetProcAddress` covers extensions, and `opengl32.dll` exports the core GL 1.1
//! entry points.
//! macOS: GTK4's Quartz `GLArea` uses NSOpenGL; the GL entry points live in OpenGL.framework.

#[cfg(target_os = "linux")]
mod linux {
    use std::ffi::{c_char, c_void, CString};
    use std::sync::OnceLock;

    type ProcAddress = unsafe extern "C" fn(*const c_char) -> *mut c_void;
    type GlxProcAddress = unsafe extern "C" fn(*const c_char) -> *mut c_void;

    fn egl() -> Option<ProcAddress> {
        static EGL: OnceLock<Option<ProcAddress>> = OnceLock::new();
        *EGL.get_or_init(|| unsafe {
            let library = libloading::Library::new("libEGL.so.1").ok()?;
            let function = library
                .get::<ProcAddress>(b"eglGetProcAddress\0")
                .ok()
                .map(|function| *function);
            std::mem::forget(library);
            function
        })
    }

    fn glx() -> Option<GlxProcAddress> {
        static GLX: OnceLock<Option<GlxProcAddress>> = OnceLock::new();
        *GLX.get_or_init(|| unsafe {
            let library = libloading::Library::new("libGL.so.1").ok()?;
            let function = library
                .get::<GlxProcAddress>(b"glXGetProcAddressARB\0")
                .ok()
                .map(|function| *function);
            std::mem::forget(library);
            function
        })
    }

    /// Returns a GL entry point for `name`, or null when the driver does not expose it.
    pub fn get_proc_address(name: &str) -> *mut c_void {
        let Ok(name) = CString::new(name) else {
            return std::ptr::null_mut();
        };
        unsafe {
            if let Some(function) = egl() {
                let pointer = function(name.as_ptr());
                if !pointer.is_null() {
                    return pointer;
                }
            }
            if let Some(function) = glx() {
                let pointer = function(name.as_ptr());
                if !pointer.is_null() {
                    return pointer;
                }
            }
            libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr())
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::{c_char, c_void, CString};
    use std::sync::OnceLock;

    type GlFn = unsafe extern "C" fn();

    fn framework() -> Option<&'static libloading::Library> {
        static OPENGL: OnceLock<Option<libloading::Library>> = OnceLock::new();
        OPENGL
            .get_or_init(|| unsafe {
                libloading::Library::new("/System/Library/Frameworks/OpenGL.framework/OpenGL").ok()
            })
            .as_ref()
    }

    /// Returns a GL entry point for `name`, or null when the framework does not expose it.
    pub fn get_proc_address(name: &str) -> *mut c_void {
        let Ok(name) = CString::new(name) else {
            return std::ptr::null_mut();
        };
        unsafe {
            if let Some(library) = framework() {
                if let Ok(symbol) = library.get::<GlFn>(name.as_bytes_with_nul()) {
                    let function: GlFn = *symbol;
                    let pointer = function as *const () as *mut c_void;
                    if !pointer.is_null() {
                        return pointer;
                    }
                }
            }
            libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr())
        }
    }
}

#[cfg(windows)]
mod windows {
    use std::ffi::{c_char, c_void, CString};
    use std::ptr;
    use std::sync::OnceLock;

    type WglProcAddress = unsafe extern "C" fn(*const c_char) -> *mut c_void;
    type CoreFn = unsafe extern "C" fn();

    struct Gl {
        /// Kept alive: the resolved entry points belong to this DLL.
        _lib: libloading::Library,
        wgl: Option<WglProcAddress>,
    }

    fn gl() -> Option<&'static Gl> {
        static GL: OnceLock<Option<Gl>> = OnceLock::new();
        GL.get_or_init(|| unsafe {
            let lib = libloading::Library::new("opengl32.dll").ok()?;
            let wgl = lib.get::<WglProcAddress>(b"wglGetProcAddress\0").ok().map(|f| *f);
            Some(Gl { _lib: lib, wgl })
        })
        .as_ref()
    }

    /// Returns a GL entry point for `name`, or null when the driver does not expose it.
    pub fn get_proc_address(name: &str) -> *mut c_void {
        let Ok(name) = CString::new(name) else {
            return ptr::null_mut();
        };
        let Some(gl) = gl() else {
            return ptr::null_mut();
        };
        unsafe {
            if let Some(wgl) = gl.wgl {
                let pointer = wgl(name.as_ptr());
                // `wglGetProcAddress` returns NULL or the sentinels 1/2/3 when it has no such
                // extension; those are not callable addresses.
                if !pointer.is_null() && pointer as usize > 3 {
                    return pointer;
                }
            }
            // Core OpenGL 1.0/1.1 functions are exported by opengl32.dll itself.
            match gl._lib.get::<CoreFn>(name.as_bytes_with_nul()) {
                Ok(symbol) => {
                    let function: CoreFn = *symbol;
                    function as *const () as *mut c_void
                }
                Err(_) => ptr::null_mut(),
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub use linux::get_proc_address;
#[cfg(target_os = "macos")]
pub use macos::get_proc_address;
#[cfg(windows)]
pub use windows::get_proc_address;

/// Convenience for callers that only need to know whether a symbol exists.
pub fn has(name: &str) -> bool {
    !get_proc_address(name).is_null()
}
