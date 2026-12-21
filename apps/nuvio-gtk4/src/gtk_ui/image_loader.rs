//! Asynchronous image loading for posters, banners and avatars.
//!
//! Downloads happen on worker threads (never the GTK thread) and land in the GTK thread through
//! `glib::idle_add_once`. Files are cached under `XDG_CACHE_HOME/NuvioNextGen/gtk-images` on Unix
//! and `%LOCALAPPDATA%\NuvioNextGen\gtk-images` on Windows, with a SHA-256 name; the cache is
//! trimmed at start-up.

use crate::gtk_ui::artwork::ArtworkWidget;
use gdk4::Texture;
use gdk_pixbuf::prelude::*;
use gdk_pixbuf::PixbufAnimation;
use gtk4::gio;
use gtk4::prelude::*;
use gtk4::Picture;
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, SystemTime};

/// 512 MB of cached images at most; older files go first.
const CACHE_LIMIT_BYTES: u64 = 512 * 1024 * 1024;
const CACHE_MAX_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);

fn client() -> &'static reqwest::blocking::Client {
    static HTTP: OnceLock<reqwest::blocking::Client> = OnceLock::new();
    HTTP.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(15))
            // Some catalog hosts (Xtream and related CDNs) reset connections without a UA.
            .user_agent(concat!("NuvioAstra/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("image client")
    })
}

/// Four download threads serve every card. Home creates hundreds of cards; one thread per image
/// exhausted the scheduler and kept the main window from painting.
fn pool() -> &'static Sender<(String, Sender<Vec<u8>>)> {
    static POOL: OnceLock<Sender<(String, Sender<Vec<u8>>)>> = OnceLock::new();
    POOL.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<(String, Sender<Vec<u8>>)>();
        let rx = std::sync::Arc::new(std::sync::Mutex::new(rx));
        for _ in 0..4 {
            let rx: std::sync::Arc<std::sync::Mutex<Receiver<(String, Sender<Vec<u8>>)>>> = rx.clone();
            std::thread::Builder::new()
                .name("nuvio-image".into())
                .spawn(move || loop {
                    let Ok((url, done)) = rx.lock().expect("image queue").recv() else {
                        return;
                    };
                    if let Some(bytes) = cached_bytes(&url) {
                        let _ = done.send(bytes);
                    }
                })
                .ok();
        }
        tx
    })
}

/// Cached covers decode on the GTK thread (a file read is faster than a thread round-trip); only
/// misses go to the pool.
fn cached_now(url: &str) -> Option<Vec<u8>> {
    let path = cache_path(url)?;
    std::fs::read(&path).ok()
}

fn request_bytes(url: String, done: Sender<Vec<u8>>) {
    let _ = pool().send((url, done));
}

/// Card images are decoded and downscaled on worker threads. Decoding on the GTK thread while
/// scrolling made Home stutter; the main thread now only uploads a ready RGBA buffer.
struct DecodedImage {
    width: i32,
    height: i32,
    channels: i32,
    stride: usize,
    pixels: Vec<u8>,
}

fn decode_pool() -> &'static Sender<(String, Sender<DecodedImage>)> {
    static POOL: OnceLock<Sender<(String, Sender<DecodedImage>)>> = OnceLock::new();
    POOL.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<(String, Sender<DecodedImage>)>();
        let rx = std::sync::Arc::new(std::sync::Mutex::new(rx));
        for _ in 0..3 {
            let rx = rx.clone();
            std::thread::Builder::new()
                .name("nuvio-decode".into())
                .spawn(move || loop {
                    let Ok((url, done)) = rx.lock().expect("decode queue").recv() else {
                        return;
                    };
                    if let Some(image) = decode_card(&url) {
                        let _ = done.send(image);
                    }
                })
                .ok();
        }
        tx
    })
}

/// Decodes the first frame and caps the bitmap at 1024 px: full-resolution covers are the main
/// GPU/draw cost when a long Home starts scrolling.
fn decode_card(url: &str) -> Option<DecodedImage> {
    let bytes = cached_bytes(url)?;
    let glib_bytes = glib::Bytes::from_owned(bytes);
    let stream = gio::MemoryInputStream::from_bytes(&glib_bytes);
    let animation = PixbufAnimation::from_stream(&stream, gio::Cancellable::NONE).ok()?;
    let pixbuf = animation.static_image()?;
    let (width, height) = (pixbuf.width(), pixbuf.height());
    let longest = width.max(height);
    let pixbuf = if longest > 1024 {
        let scale = 1024.0 / longest as f64;
        pixbuf.scale_simple(
            (width as f64 * scale).round() as i32,
            (height as f64 * scale).round() as i32,
            gdk_pixbuf::InterpType::Bilinear,
        )?
    } else {
        pixbuf
    };
    let channels = pixbuf.n_channels();
    let stride = pixbuf.rowstride() as usize;
    let pixels = pixbuf.read_pixel_bytes();
    Some(DecodedImage {
        width: pixbuf.width(),
        height: pixbuf.height(),
        channels,
        stride,
        pixels: pixels.as_ref().to_vec(),
    })
}

fn texture_from_decoded(image: DecodedImage) -> Option<Texture> {
    let format = if image.channels == 4 {
        gdk4::MemoryFormat::R8g8b8a8
    } else {
        gdk4::MemoryFormat::R8g8b8
    };
    let bytes = glib::Bytes::from_owned(image.pixels);
    let texture =
        gdk4::MemoryTexture::new(image.width, image.height, format, &bytes, image.stride);
    Some(texture.upcast())
}

/// Decoded card textures are reused by URL: the same poster appears in several rows, and scrolling
/// back to a row must not decode (or download) it again. Budgeted by estimated RGBA size, because
/// a handful of full-resolution covers can be much larger than hundreds of small ones.
const MEMORY_BYTES: usize = 192 * 1024 * 1024;

#[derive(Default)]
struct MemoryCache {
    map: HashMap<String, (Texture, usize)>,
    bytes: usize,
}

thread_local! {
    static MEMORY: RefCell<MemoryCache> = RefCell::new(MemoryCache::default());
}

fn memory_get(url: &str) -> Option<Texture> {
    MEMORY.with(|cache| cache.borrow().map.get(url).map(|(texture, _)| texture.clone()))
}

fn memory_put(url: &str, texture: &Texture) {
    let size = texture.width() as usize * texture.height() as usize * 4;
    MEMORY.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.map.contains_key(url) || cache.bytes + size > MEMORY_BYTES {
            return;
        }
        cache.bytes += size;
        cache.map.insert(url.to_string(), (texture.clone(), size));
    });
}

fn cache_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join("Library").join("Caches"))?;
    #[cfg(all(unix, not(target_os = "macos")))]
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))?;
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("APPDATA"))
        .map(PathBuf::from)?;
    let dir = base.join("NuvioNextGen").join("gtk-images");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

fn cache_path(url: &str) -> Option<PathBuf> {
    let dir = cache_dir()?;
    let mut hasher = Sha256::new();
    hasher.update(url.as_bytes());
    Some(dir.join(format!("{:x}", hasher.finalize())))
}

/// Some sources (Trakt lists in particular) return image addresses without a scheme, e.g.
/// `media.trakt.tv/movies/.../poster.webp`. `reqwest` cannot fetch a relative URL, so the poster
/// silently never appears. Turn a host-like address into an absolute https one.
fn normalize_url(url: &str) -> Cow<'_, str> {
    let url = url.trim();
    if url.starts_with("//") {
        return Cow::Owned(format!("https:{url}"));
    }
    if url.starts_with("http://") {
        return Cow::Owned(format!("https://{}", &url[7..]));
    }
    if url.starts_with("https://") || url.starts_with("data:") || url.starts_with("blob:") {
        return Cow::Borrowed(url);
    }
    let first = url.split('/').next().unwrap_or("");
    let suffix = first.rsplit('.').next().unwrap_or("");
    let is_file = ["jpg", "jpeg", "png", "webp", "gif", "svg", "avif", "bmp"]
        .contains(&suffix.to_ascii_lowercase().as_str());
    if first.contains('.')
        && !is_file
        && suffix.len() >= 2
        && suffix.chars().all(|c| c.is_ascii_alphabetic())
    {
        Cow::Owned(format!("https://{url}"))
    } else {
        Cow::Borrowed(url)
    }
}

/// GdkTexture handles the common formats; gdk-pixbuf covers the rest (GIF/WebP/AVIF…). A GIF
/// without the animation path still shows its first frame instead of the letter placeholder.
fn texture_from_glib(bytes: &glib::Bytes) -> Option<Texture> {
    if let Ok(texture) = Texture::from_bytes(bytes) {
        return Some(texture);
    }
    let stream = gio::MemoryInputStream::from_bytes(bytes);
    let animation = PixbufAnimation::from_stream(&stream, gio::Cancellable::NONE).ok()?;
    let pixbuf = animation.static_image()?;
    Some(Texture::for_pixbuf(&pixbuf))
}

/// Completed-download/decode hand-offs waiting on the GTK thread. One shared 30 ms
/// dispatcher drains them all: Home creates hundreds of cards, and a repeating glib timer
/// per image (the old shape) kept the main loop waking hundreds of sources per second
/// while anything was loading.
enum PendingImage {
    Bytes(Receiver<Vec<u8>>, Box<dyn FnOnce(Vec<u8>) + 'static>),
    Decoded(Receiver<DecodedImage>, Box<dyn FnOnce(DecodedImage) + 'static>),
}

thread_local! {
    static PENDING_IMAGES: RefCell<Vec<PendingImage>> = RefCell::new(Vec::new());
    static IMAGE_DISPATCHER: RefCell<Option<glib::SourceId>> = RefCell::new(None);
}

fn queue_pending(image: PendingImage) {
    PENDING_IMAGES.with(|pending| pending.borrow_mut().push(image));
    IMAGE_DISPATCHER.with(|dispatcher| {
        if dispatcher.borrow().is_none() {
            *dispatcher.borrow_mut() = Some(glib::timeout_add_local(Duration::from_millis(30), dispatch_images));
        }
    });
}

fn dispatch_images() -> glib::ControlFlow {
    let pending = PENDING_IMAGES.with(|pending| std::mem::take(&mut *pending.borrow_mut()));
    let mut ready: Vec<Box<dyn FnOnce()>> = Vec::new();
    let mut remaining: Vec<PendingImage> = Vec::new();
    for image in pending {
        match image {
            PendingImage::Bytes(rx, done) => match rx.try_recv() {
                Ok(bytes) => {
                    ready.push(Box::new(move || done(bytes)));
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => remaining.push(PendingImage::Bytes(rx, done)),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
            },
            PendingImage::Decoded(rx, done) => match rx.try_recv() {
                Ok(decoded) => {
                    ready.push(Box::new(move || done(decoded)));
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => remaining.push(PendingImage::Decoded(rx, done)),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
            },
        }
    }
    PENDING_IMAGES.with(|pending| *pending.borrow_mut() = remaining);
    for run in ready {
        run();
    }
    let still_pending = PENDING_IMAGES.with(|pending| !pending.borrow().is_empty());
    if still_pending {
        glib::ControlFlow::Continue
    } else {
        IMAGE_DISPATCHER.with(|dispatcher| {
            let _ = dispatcher.borrow_mut().take();
        });
        glib::ControlFlow::Break
    }
}

/// Loads `url` into `picture` without blocking the GTK thread. An empty URL just hides the widget.
pub fn load_image_async(picture: &Picture, url: Option<&str>) {
    let Some(url) = url
        .map(normalize_url)
        .filter(|value| !value.is_empty())
        .map(|value| value.into_owned())
    else {
        picture.set_paintable(None::<&gdk4::Paintable>);
        return;
    };
    let weak = picture.downgrade();
    if let Some(bytes) = cached_now(&url) {
        let bytes = glib::Bytes::from_owned(bytes);
        if let Some(texture) = texture_from_glib(&bytes) {
            if let Some(picture) = weak.upgrade() {
                picture.set_paintable(Some(&texture));
            }
        }
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    request_bytes(url, tx);
    queue_pending(PendingImage::Bytes(rx, Box::new(move |bytes| {
        let bytes = glib::Bytes::from_owned(bytes);
        if let Some(texture) = texture_from_glib(&bytes) {
            if let Some(picture) = weak.upgrade() {
                picture.set_paintable(Some(&texture));
            }
        }
    })));
}

/// Loads a card cover, playing animated GIF/WebP covers frame by frame when the file is animated.
///
/// `ready` runs once, the first time a frame is available (so the letter fallback can hide).
pub fn load_artwork_async(url: &str, target: ArtworkWidget, ready: impl Fn() + 'static) {
    let url = normalize_url(url).into_owned();
    if url.is_empty() {
        return;
    }
    let ready: std::rc::Rc<std::cell::RefCell<Option<Box<dyn Fn()>>>> =
        std::rc::Rc::new(std::cell::RefCell::new(Some(Box::new(ready))));
    if let Some(bytes) = cached_now(&url) {
        let bytes = glib::Bytes::from_owned(bytes);
        let stream = gio::MemoryInputStream::from_bytes(&bytes);
        match PixbufAnimation::from_stream(&stream, gio::Cancellable::NONE) {
            Ok(animation) if !animation.is_static_image() => {
                if let Some(ready) = ready.borrow_mut().take() {
                    ready();
                }
                play_animation(target, animation);
            }
            Ok(animation) => {
                if let Some(pixbuf) = animation.static_image() {
                    target.set_texture(Texture::for_pixbuf(&pixbuf));
                } else if let Ok(texture) = Texture::from_bytes(&bytes) {
                    target.set_texture(texture);
                }
                if let Some(ready) = ready.borrow_mut().take() {
                    ready();
                }
            }
            Err(_) => {
                if let Ok(texture) = Texture::from_bytes(&bytes) {
                    target.set_texture(texture);
                    if let Some(ready) = ready.borrow_mut().take() {
                        ready();
                    }
                }
            }
        }
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    request_bytes(url, tx);
    let weak = target.downgrade();
    queue_pending(PendingImage::Bytes(rx, Box::new(move |bytes| {
        let bytes = glib::Bytes::from_owned(bytes);
        let stream = gio::MemoryInputStream::from_bytes(&bytes);
        let Some(target) = weak.upgrade() else { return };
        match PixbufAnimation::from_stream(&stream, gio::Cancellable::NONE) {
            Ok(animation) if !animation.is_static_image() => {
                if let Some(ready) = ready.borrow_mut().take() {
                    ready();
                }
                play_animation(target, animation);
            }
            Ok(animation) => {
                if let Some(pixbuf) = animation.static_image() {
                    target.set_texture(Texture::for_pixbuf(&pixbuf));
                } else if let Ok(texture) = Texture::from_bytes(&bytes) {
                    target.set_texture(texture);
                }
                if let Some(ready) = ready.borrow_mut().take() {
                    ready();
                }
            }
            Err(_) => {
                if let Ok(texture) = Texture::from_bytes(&bytes) {
                    target.set_texture(texture);
                    if let Some(ready) = ready.borrow_mut().take() {
                        ready();
                    }
                }
            }
        }
    })));
}

fn play_animation(target: ArtworkWidget, animation: PixbufAnimation) {
    let iter = animation.iter(None);
    if let Some(pixbuf) = Some(iter.pixbuf()) {
        target.set_texture(Texture::for_pixbuf(&pixbuf));
    }
    let token = target.animation_token();
    schedule_frame(target.downgrade(), iter, token);
}

fn schedule_frame(
    target: glib::WeakRef<ArtworkWidget>,
    iter: gdk_pixbuf::PixbufAnimationIter,
    token: u64,
) {
    let delay = iter
        .delay_time()
        .unwrap_or(Duration::from_millis(100))
        .clamp(Duration::from_millis(30), Duration::from_millis(500));
    glib::timeout_add_local_once(delay, move || {
        let Some(target) = target.upgrade() else { return };
        if target.animation_token() != token {
            return;
        }
        iter.advance(SystemTime::now());
        let pixbuf = iter.pixbuf();
        if target.is_mapped() {
            target.set_texture(Texture::for_pixbuf(&pixbuf));
        }
        schedule_frame(target.downgrade(), iter, token);
    });
}

/// Loads `url` and hands the decoded texture to `done` on the GTK thread.
pub fn load_texture_async(url: &str, done: impl Fn(gdk4::Texture) + 'static) {
    let url = normalize_url(url).into_owned();
    if url.is_empty() {
        return;
    }
    if let Some(texture) = memory_get(&url) {
        done(texture);
        return;
    }
    let cache_key = url.clone();
    let (tx, rx) = std::sync::mpsc::channel::<DecodedImage>();
    let _ = decode_pool().send((url, tx));
    queue_pending(PendingImage::Decoded(rx, Box::new(move |image| {
        if let Some(texture) = texture_from_decoded(image) {
            memory_put(&cache_key, &texture);
            done(texture);
        }
    })));
}

/// At most this many covers download at once: Home builds hundreds of cards and the host must
/// not be hit with hundreds of parallel requests (which made the first paint crawl).
const MAX_DOWNLOADS: usize = 8;

fn download_semaphore() -> &'static (std::sync::Mutex<usize>, std::sync::Condvar) {
    static SEMAPHORE: OnceLock<(std::sync::Mutex<usize>, std::sync::Condvar)> = OnceLock::new();
    SEMAPHORE.get_or_init(|| (std::sync::Mutex::new(0), std::sync::Condvar::new()))
}

struct DownloadSlot;

impl DownloadSlot {
    fn acquire() -> Self {
        let (lock, condvar) = download_semaphore();
        let mut active = lock.lock().unwrap();
        while *active >= MAX_DOWNLOADS {
            active = condvar.wait(active).unwrap();
        }
        *active += 1;
        Self
    }
}

impl Drop for DownloadSlot {
    fn drop(&mut self) {
        let (lock, condvar) = download_semaphore();
        let mut active = lock.lock().unwrap();
        *active = active.saturating_sub(1);
        condvar.notify_one();
    }
}

fn cached_bytes(url: &str) -> Option<Vec<u8>> {
    let path = cache_path(url)?;
    if let Ok(bytes) = std::fs::read(&path) {
        return Some(bytes);
    }
    let _slot = DownloadSlot::acquire();
    let data = client().get(url).send().ok()?.error_for_status().ok()?.bytes().ok()?.to_vec();
    let _ = std::fs::write(&path, &data);
    Some(data)
}

/// Removes expired files and trims the cache to its size limit (called once at start-up).
pub fn cleanup_cache() {
    let Some(dir) = cache_dir() else { return };
    let Ok(entries) = std::fs::read_dir(&dir) else { return };
    let now = SystemTime::now();
    let mut files: Vec<(PathBuf, u64, SystemTime)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let metadata = entry.metadata().ok()?;
            if !metadata.is_file() {
                return None;
            }
            let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            Some((path, metadata.len(), modified))
        })
        .collect();
    let mut total: u64 = 0;
    for (path, size, modified) in &files {
        if now.duration_since(*modified).unwrap_or_default() > CACHE_MAX_AGE {
            let _ = std::fs::remove_file(path);
        } else {
            total += size;
        }
    }
    if total <= CACHE_LIMIT_BYTES {
        return;
    }
    files.sort_by_key(|(_, _, modified)| *modified);
    for (path, size, _) in files {
        if total <= CACHE_LIMIT_BYTES {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(size);
        }
    }
}

/// True when the URL looks like something `Texture::from_bytes` can decode over HTTP
/// (a scheme-less host such as `media.trakt.tv/...` counts once normalized).
pub fn is_remote(url: &str) -> bool {
    let normalized = normalize_url(url);
    normalized.starts_with("http://") || normalized.starts_with("https://")
}

/// The directory the cache uses (tests/diagnostics).
pub fn dir() -> Option<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(cache_dir).as_deref()
}
