# المرحلة 1 (المحدّثة) — البنية التحتية، مشغل GTK4 الأصلي، و OpenGL Render Context

> **النسخة:** 2.1 — 28 نوفمبر 2026
> **المشروع الجديد:** `D:\opencode\NuvioAstragtk4`
> **المشروع القديم:** `D:\opencode\NuvioAstra` — مرجع فقط، لا تُعدّله
> **المسار الجديد للبرنامج:** `apps/nuvio-gtk4/` داخل المشروع الجديد
> **مجلد وثائق التحويل:** `gtk4-migration/` داخل المشروع الجديد
> **الحالة:** خطة تنفيذ جاهزة لـ OpenCode
> **الهدف:** مشغل فيديو كامل داخل `gtk4::GLArea` عبر `mpv_render_context` يعمل على Wayland و X11، دون `wid` أو `XShape` أو WebKitGTK.

---

## 0. ملخص تنفيذي وقرارات معمارية

### 0.1 لماذا لا نضيف ميزة `gtk4-ui` إلى `apps/nuvio-desktop`؟

النسخة السابقة من الخطة كانت تضيف GTK4 إلى تطبيق Tauri نفسه. هذا **غير آمن تقنياً** ولا يحقق هدف التغليف:

1. Tauri على Linux يربط **GTK3 + WebKitGTK**، أما واجهة GTK4 فتربط **GTK4**. استخدام GTK3 و GTK4 في نفس العملية غير مدعوم؛ المكتبتان تصدّران رموزاً متطابقة (`gtk_init` وغيرها)، وقد يستدعي GTK4 رمز GTK3 حسب ترتيب الربط.
2. مجرد وجود `tauri` في الاعتماديات يعني بقاء `webkit2gtk` في `ldd`، وهو ما تمنعه المرحلة 4 صراحةً.
3. `AppState` الحالي يعتمد على أنواع Tauri (`AppHandle`, `WebviewWindow`, `tauri::State`)، ولا يمكن استدعاؤه من واجهة GTK4 مباشرة.

### 0.2 القرار المعماري

**موقع المشروعين:**

```
D:\opencode\
├── NuvioAstra\                 # القديم: Tauri + WebView — مرجع فقط
└── NuvioAstragtk4\             # الجديد: مشروع GTK4 المستقل
    ├── apps/
    │   ├── nuvio-desktop/      # منسوخ من القديم للمرجع حتى اكتمال استخراج النواة
    │   └── nuvio-gtk4/         # ★ البرنامج الجديد: GTK4 فقط، بلا Tauri
    ├── crates/
    │   ├── nuvio-app/          # ★ نواة مشتركة مستقلة عن الواجهة (تبدأ في المرحلة 1)
    │   └── nuvio-player/       # المشغل + جسر OpenGL الجديد
    └── gtk4-migration/         # ★ وثائق المراحل
```

> نسخة المشروع الجديد أُخذت من شجرة عمل `NuvioAstra` مع استبعاد `target/`, `dist/`, `.git/`, `node_modules/`، والملفات المحلية `local.properties` و`nuvio-desktop-release`. المشروع القديم لم يُعدّل.

- `apps/nuvio-gtk4` **ليس عضواً في workspace الأم**؛ يُضاف إلى `exclude` ويحتوي `[workspace]` خاصاً به. بذلك يبقى بناء Windows الحالي كما هو، ولا يتأثر `cargo build` أو `cargo test --workspace` في المشروع الجديد.
- `crates/nuvio-app` عضو عادي في الـ workspace، ولا يعتمد على GTK أو Tauri.
- يبدأ `nuvio-app` في المرحلة 1 بنقل `audio_sync.rs` فقط + واجهة `PlayerSession`. ثم تتوسّع المرحلة 2 بنقل `AppCore` والخدمات تدريجياً.
- يبقى مسار Linux القديم (X11 `wid` + `XShape`) داخل `nuvio-player` تحت ميزة `gtk3-embed`، حتى لا ينكسر بناء Tauri الحالي.
- يبقى `apps/nuvio-desktop` في المشروع الجديد مؤقتاً كمصدر للخدمات والاختبارات المرجعية، ويُحذف بعد اكتمال نقل `nuvio-app` في المراحل 2–4.

### 0.3 ما لا يتغيّر في المرحلة 1

- `apps/nuvio-desktop` (Tauri) داخل المشروع الجديد يظل قابلاً للبناء على Windows و Linux كمرجع للمقارنة.
- `apps/nuvio-desktop/web` لا يُعدّل في المرحلة 1.
- `crates/nuvio-player` على Windows لا يتغيّر سلوكه.
- لا حذف لأي وحدة أو شاشة موجودة.
- **المشروع القديم `D:\opencode\NuvioAstra` لا يُفتح للتعديل ولا يُبنى منه بعد الآن.**

---

## 1. تصحيحات تقنية للنسخة السابقة من الخطة

| # | ما ورد في النسخة السابقة | المشكلة | التصحيح في هذه النسخة |
|---|---|---|---|
| 1 | إضافة `gtk4-ui` إلى `apps/nuvio-desktop` | GTK3 + GTK4 في عملية واحدة | حزمة `apps/nuvio-gtk4` مستقلة |
| 2 | `libloading = "0.8"` | المستودع يستخدم `0.9` بالفعل | لا تغيير؛ `0.9.1` |
| 3 | `Player::open_headless` ثم `load` داخل نفس الدالة | `mpv_render_context_create` يجب أن يسبق أي `loadfile`، وإلا يفشل تهيئة الفيديو | فصل الإنشاء عن التحميل: `open_headless` لا تحمّل، و`load` تُستدعى بعد نجاح ربط GL |
| 4 | `MpvGlContext::new` مع `std::mem::forget(lib)` | تسريب `Library` عند كل إنشاء، وتعريض مؤشرات الدوال للبطلان | تخزين `Library` داخل البنية |
| 5 | تمرير `Box<Box<dyn Fn>>` كـ `ctx` | تحويلات هشة بين الأنواع | `ProcResolver` و `Wakeup` newtypes ثابتة |
| 6 | عدم إلغاء `update_callback` قبل `free` | احتمال وصول نداء بعد تحرير السياق | إلغاء النداء أولاً في `Drop` |
| 7 | عدم استدعاء `mpv_render_context_report_swap` | توقيت غير دقيق للفيديو | استدعاؤه بعد كل رسم ناجح |
| 8 | `attach_mpv_gl` قبل تحقق `realize` | `make_current` قد يفشل أو يُنشئ السياق على FBO خاطئ | الربط داخل `connect_realize` + `connect_unrealize` |
| 9 | `GLArea` مع `auto_render=false` دون إدارة redraw | لا يظهر فيديو جديد | علم `AtomicBool` + مؤقت 16ms يستدعي `queue_render` |
| 10 | شريط التقديم يرسل `Seek` مع كل تغيير | قفزات وترجيع أثناء السحب | `GestureClick`: بدء السحب/الإفلات فقط |
| 11 | `CssProvider::load_from_data` | مهجور منذ GTK 4.12 | `load_from_string` |
| 12 | `gtk4 = "0.9"` / `glib = "0.20"` | إصدارات 2024 | `gtk4 0.11.5` / `glib 0.22` (MSRV 1.92، والمستودع على 1.96) |
| 13 | `PlayerCommand::SetEnhancement` يُرسل لكن `linux.rs` يتجاهله | زر Anime4K بلا أثر | تفعيل `picture.rs` على Linux وكتابة الشيدرات إلى كاش XDG |
| 14 | لا يوجد ربط لمزامنة الصوت | خطة المرحلة 1 تذكرها كأنها منجزة | نقل `audio_sync.rs` إلى `nuvio-app` وربط الزر |
| 15 | لا معالجة لأخطاء الفيديو/Buffering/المسارات | مشغل ناقص | Overlay خطأ + Spinner + قوائم صوت/ترجمة مبنية من `PlayerSnapshot` |
| 16 | إضافة GTK4 بجانب `gtk = 0.18` في `nuvio-player` | سحب GTK3 إلى برنامج GTK4 | جعل اعتماديات GTK3 خلف ميزة `gtk3-embed` |
| 17 | `epoxy = "0.1"` لتحميل دوال OpenGL | حزمة `epoxy 0.1` تعتمد `gl_generator 0.9` ← `xml-rs 0.7` المسحوب؛ فشل حل الاعتماديات | استبدالها بـ `glow 0.18` + `gl_loader.rs` (`eglGetProcAddress` / `glXGetProcAddressARB` / `dlsym`) |

---

## 2. خريطة الميزات المحدّثة (كي لا تُفقد أي وحدة جديدة)

### 2.1 وحدات Backend المضافة

| الوحدة | المصدر | الوظيفة | المرحلة |
|---|---|---|---|
| قوائم التشغيل / M3U | `playlists.rs`, `services/m3u.rs` | إضافة/حذف/قراءة قوائم M3U، دمج القنوات | 4.1 |
| Simkl | `simkl.rs`, `services/simkl.rs` | Device flow، scrobble، استيراد القائمة | 4.2 |
| TMDB | `tmdb.rs`, `services/tmdb.rs` | بحث/كيانات/أعمال الممثلين والمخرجين | 3.1، 3.3 |
| MDBList | `mdblist.rs`, `services/mdblist.rs` | تقييمات خارجية وdevice flow | 3.1، 4.2 |
| المصادر | `sources.rs` | آخر رابط مستخدم لكل عنوان | 3.2 |
| Discord | `discord.rs`, `services/discord.rs` | Rich Presence | 4.2 (+ hook في المشغل) |
| Debrid | `debrid.rs`, `services/debrid.rs` | فك روابط Torrent/Share عبر المزودين | 3.2، 4.2 |
| مزامنة الصوت | `audio_sync.rs` | مزامنة الترجمة بالصوت | 1.4 |
| P2P | `p2p.rs`, `crates/nuvio-p2p` | تشغيل التورنت | 3.2 |
| الحساب/PIN | `account.rs`, `manage.rs` | بروفايلات، قفل PIN، مزامنة | 2.2 |
| الرئيسية | `services/home.rs`, `api::home_rows` | صفوف، Hero، متابعة | 2.4 |

### 2.2 مكوّنات الواجهة الجديدة

| المكوّن | المصدر | المقابل في GTK4 | المرحلة |
|---|---|---|---|
| `WhoIsWatching.tsx` | اختيار البروفايل | `gtk_ui/screens/who_is_watching.rs` | 2.2 |
| `TmdbEntity.tsx` | صفحة شخص/شركة | `gtk_ui/screens/tmdb_entity.rs` | 3.3 |
| `CollectionsEditor.tsx` | محرر المجموعات | `gtk_ui/components/collections_editor.rs` | 2.4 / 4.2 |
| `M3uDialog.tsx` | نافذة قائمة M3U | `gtk_ui/components/m3u_dialog.rs` | 4.1 |
| `ControlsSettings.tsx` | إعدادات التحكم | `gtk_ui/screens/settings/controls.rs` | 4.2 |
| `earSync.ts` | مزامنة الترجمة بالصوت | `player.rs` + `nuvio_app::audio_sync` | 1.4 |

### 2.3 مصفوفة التغطية الكاملة

| الميزة | الحالة الحالية | المرحلة | بوابة القبول |
|---|---|---|---|
| مشغل الفيديو الكامل | Tauri + X11 | 1 | Wayland + X11، صوت/ترجمة/فلاتر/مزامنة |
| البروفايلات + PIN | Tauri | 2 | اختيار عند الإقلاع + قفل |
| الرئيسية + Hero + متابعة | Tauri | 2 | صفوف حقيقية من `home_rows` |
| التفاصيل + التقييمات + تريلر | Tauri | 3 | MDList + Trailer |
| المصادر + Debrid + P2P | Tauri | 3 | تشغيل رابط مختار |
| كيانات TMDB | Tauri | 3 | أعمال شخص/مخرج |
| البحث + المكتبة | Tauri | 3 | فوري + مفضلة + سجل |
| البث المباشر + M3U + EPG | Tauri | 4.1 | 3 أعمدة + إضافة قائمة |
| الإعدادات الشاملة | Tauri | 4.2 | كل اللوحات مربوطة |
| التغليف Linux | AppImage/deb مع WebKit | 4.3 | `libgtk-4` + `libmpv` فقط |
| Servers (Plex/Silo) | Tauri | 4.4 | لا تُفقد |
| التنزيلات | Tauri | 4.4 | لا تُفقد |
| Party / Watch sync | Tauri | 4.4 | لا تُفقد |
| PiP | Tauri | 4.4 | نافذة GTK4 أصلية |
| التحديث/Deep links | Tauri | 4.4 | لا تُفقد |
| الرقابة الأبوية / تخطي المقدمة | Tauri | 4.4 | لا تُفقد |
| الخطوط / آخر مصدر | Tauri | 4.4 | لا تُفقد |
| Bench/Self-test/UI-test | Tauri | 4.4 | Harness جديد |

> **قاعدة صارمة:** لا تُحذف وحدة من `apps/nuvio-desktop/src` قبل وجود مقابل عامل في `crates/nuvio-app` أو `apps/nuvio-gtk4` مع اختبار قبول.

---

## 3. متطلبات النظام

### 3.1 Linux

```bash
sudo apt install build-essential pkg-config \
  libgtk-4-dev libmpv-dev \
  libwayland-dev libx11-dev libxkbcommon-dev
```

- GTK 4.12 أو أحدث.
- libmpv 0.35 أو أحدث (API 2.x).
- OpenGL 3.3 أو GLES 2.0.
- Rust 1.92+ (مطلوب من `gtk4 0.11.5`).

### 3.2 التحقق

```bash
pkg-config --modversion gtk4 mpv
rustc --version
```

---

## 4. الخطوة 1 — Cargo والهيكلة

### 4.1 `Cargo.toml` (جذر الـ workspace)

```toml
[workspace]
resolver = "3"
members = [
    "crates/nuvio-core",
    "crates/nuvio-store",
    "crates/nuvio-player",
    "crates/nuvio-sync",
    "crates/nuvio-p2p",
    "crates/nuvio-plugins",
    "crates/nuvio-app",          # جديد
    "apps/nuvio-probe",
    "apps/nuvio-desktop",
]
exclude = ["apps/nuvio-gtk4"]    # برنامج GTK4 مستقل
```

### 4.2 `crates/nuvio-player/Cargo.toml`

المطلوب هو **عزل GTK3**، وليس إضافة `libloading` (موجود 0.9):

```toml
[features]
default = ["gtk3-embed"]
# المسار القديم: تضمين mpv في نافذة GTK3/X11 (Tauri).
gtk3-embed = ["dep:gtk", "dep:gdk", "dep:gdkwayland-sys", "dep:gdkx11-sys"]

[dependencies]
libloading = "0.9"
thiserror = { workspace = true }
serde = { workspace = true }

[target.'cfg(not(windows))'.dependencies]
gtk = { version = "0.18", optional = true }
gdk = { version = "0.18", optional = true }
gdkwayland-sys = { version = "0.18", optional = true }
gdkx11-sys = { version = "0.18", optional = true }
x11 = { version = "2.21", features = ["xlib"] }
libc = "0.2"
```

### 4.3 `crates/nuvio-player/src/lib.rs`

```rust
#[cfg(windows)]
mod enhance;
mod picture;                    // كان #[cfg(windows)] — أصبح مشتركاً
mod visuals;                    // جديد: Motion / Enhancement / MOVIES
pub mod mpv;

#[cfg(all(target_os = "linux", feature = "gtk4-render"))]
pub mod render_gl;              // لا يعتمد على GTK، فقط libmpv + libloading

#[cfg(windows)]
pub mod player;
#[cfg(windows)]
pub mod win;

#[cfg(not(windows))]
mod linux;
#[cfg(not(windows))]
pub use linux::*;

pub use picture::{AnimeMode, Picture};
pub use visuals::{Enhancement, Motion};
```

> `gtk4-render` ميزة فارغة (marker) تُفعّل وحدة `render_gl` فقط، حتى لا يتغيّر Windows.

### 4.4 `crates/nuvio-player/src/visuals.rs` (جديد)

انقل `Motion` و `Enhancement` من `enhance.rs` و `linux.rs` إلى هذا الملف، مع:

```rust
use crate::picture::{self, Picture, Weight};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Motion { #[default] Off, Steady, Fluid }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Enhancement { #[default] Off, Movies, AnimeFast, AnimeQuality }

impl Enhancement {
    pub fn name(self) -> &'static str { /* off / movies / animeFast / animeQuality */ }
    pub fn from_name(name: &str) -> Self { /* ... */ }
    pub fn weight(self) -> Option<Weight> {
        match self {
            Enhancement::AnimeFast => Some(Weight::Fast),
            Enhancement::AnimeQuality => Some(Weight::Quality),
            _ => None,
        }
    }
}

/// إعدادات "تحسين الأفلام" المشتركة (نفس قيم Windows).
pub const MOVIES: &[(&str, &str)] = &[
    ("deband", "yes"),
    ("deband-iterations", "4"),
    ("deband-threshold", "64"),
    ("deband-range", "20"),
    ("deband-grain", "24"),
    ("scale", "ewa_lanczossharp"),
    ("tone-mapping", "spline"),
    ("hdr-compute-peak", "yes"),
    ("hdr-contrast-recovery", "0.30"),
];

/// mpv يقرأ الشيدرات من ملفات فقط. Linux: XDG_CACHE_HOME.
pub fn write_shaders(list: &[(String, String)]) -> std::io::Result<Vec<String>> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("NuvioNextGen").join("mpv-shaders").join("anime4k-v4");
    std::fs::create_dir_all(&dir)?;
    let mut files = Vec::with_capacity(list.len());
    for (name, text) in list {
        let path = dir.join(name);
        if std::fs::read_to_string(&path).map_or(true, |current| current != *text) {
            std::fs::write(&path, text)?;
        }
        files.push(path.to_string_lossy().into_owned());
    }
    Ok(files)
}
```

ثم في `enhance.rs` (Windows) و `linux.rs`:

```rust
use crate::visuals::{Enhancement, Motion, MOVIES};
```

واحذف التعريفات المكررة من `linux.rs` (`Motion`, `Enhancement`, `AnimeMode`, `Picture`).

### 4.5 `crates/nuvio-app/Cargo.toml` (جديد)

```toml
[package]
name = "nuvio-app"
description = "Nuvio Astra UI-agnostic application core (no Tauri, no GTK)."
edition.workspace = true
version.workspace = true
license.workspace = true
publish.workspace = true

[features]
default = []
gtk3-embed = ["nuvio-player/gtk3-embed"]

[dependencies]
nuvio-core = { path = "../nuvio-core" }
nuvio-player = { path = "../nuvio-player", default-features = false }
```

### 4.6 نقل `audio_sync.rs`

1. `git mv apps/nuvio-desktop/src/audio_sync.rs crates/nuvio-app/src/audio_sync.rs`
2. `crates/nuvio-app/src/lib.rs`:
   ```rust
   //! Shared application core: no Tauri types here.
   pub mod audio_sync;
   ```
3. `apps/nuvio-desktop/src/main.rs`: احذف `mod audio_sync;`.
4. `apps/nuvio-desktop/src/watching.rs`: استبدل `crate::audio_sync` بـ `nuvio_app::audio_sync`.
5. `apps/nuvio-desktop/Cargo.toml`: أضف
   ```toml
   nuvio-app = { path = "../../crates/nuvio-app" }
   ```
6. لا تضف `gtk3-embed` إلى `nuvio-app` في Tauri؛ `audio_sync` لا يحتاج مسار GTK3.

**بوابة القبول:** `cargo test -p nuvio-app` ينجح، والتطبيق الحالي يبني على Windows.

### 4.7 `apps/nuvio-gtk4/Cargo.toml` (البرنامج الجديد)

```toml
[package]
name = "nuvio-gtk4"
description = "Nuvio Astra — native GTK4 + libmpv Linux client."
edition = "2024"
version = "0.1.0"
license = "GPL-3.0-only"
publish = false

# يجعل الحزمة مستقلة عن workspace الأم (حتى لا يبنيها cargo على Windows).
[workspace]

[dependencies]
gtk4 = { version = "0.11.5", features = ["v4_12"] }
gdk4 = "0.11.5"
glib = "0.22"
gio = "0.22"
# بديل epoxy: crate epoxy 0.1 لا يُحلّ اليوم (xml-rs 0.7 مسحوب).
glow = "0.18"
libc = "0.2"
libloading = "0.9"

nuvio-player = { path = "../../crates/nuvio-player", default-features = false, features = ["gtk4-render"] }
nuvio-app = { path = "../../crates/nuvio-app", default-features = false }

[profile.release]
lto = "thin"
codegen-units = 1
strip = true
```

> **لا** تضف `tauri` أو `webkit2gtk` أو `gtk = 0.18` هنا. تحقق بعد البناء:
> ```bash
> ldd target/release/nuvio-gtk4 | grep -E 'gtk-3|webkit2gtk' || echo "OK: no GTK3/WebKit"
> ```

---

## 5. الخطوة 2 — جسر OpenGL في `crates/nuvio-player/src/render_gl.rs`

هذا الملف لا يعتمد على GTK. يستقبل `mpv_handle` ومؤشر دالة `get_proc_address` من طبقة GTK.

```rust
//! OpenGL render-context bridge for libmpv (Wayland & X11).
//!
//! Lifecycle contract:
//!   1. `mpv_initialize()` must already have returned Ok.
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

type CreateFn =
    unsafe extern "C" fn(*mut *mut c_void, *mut c_void, *mut MpvRenderParam) -> c_int;
type SetUpdateCbFn = unsafe extern "C" fn(
    *mut c_void,
    Option<unsafe extern "C" fn(*mut c_void)>,
    *mut c_void,
);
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
    // SAFETY: ctx is the ProcResolver we allocated in `new`.
    let resolver = unsafe { &*(ctx as *const ProcResolver) };
    let name = unsafe { CStr::from_ptr(name) }.to_string_lossy();
    (resolver.0)(&name)
}

unsafe extern "C" fn update_trampoline(ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    // SAFETY: ctx is the Wakeup we allocated in `set_update_callback`.
    let wakeup = unsafe { &*(ctx as *const Wakeup) };
    (wakeup.0)();
}

/// Not `Send`: create, render and drop it on the GL/GTK main thread only.
pub struct MpvGlContext {
    ctx: *mut c_void,
    _lib: Library,
    create_fn_unused: CreateFn, // keeps the ABI type documented; not called after new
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
        let mut advanced: c_int = 0; // enabled later, after threading is proven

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
            // SAFETY: we just allocated it and never stored it.
            unsafe { drop(Box::from_raw(resolver)) };
            return Err(PlayerError::Mpv(format!(
                "mpv_render_context_create failed: {code}"
            )));
        }

        Ok(Self {
            ctx,
            _lib: lib,
            create_fn_unused: create,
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

    /// Call on the GL thread, after `queue_render` / a wakeup.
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
        let mut flip_y: c_int = 1; // GTK4's GLArea texture is bottom-up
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
        // SAFETY: clear the callback first, then free the context, then our boxes.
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
```

### 5.2 `apps/nuvio-gtk4/src/gl_loader.rs`

`epoxy` غير قابل للاستخدام اليوم، لذلك تحميل دوال GL يتم يدوياً:

1. `eglGetProcAddress` من `libEGL.so.1` (Wayland/EGL ومعظم X11).
2. `glXGetProcAddressARB` من `libGL.so.1` (GLX).
3. `dlsym(RTLD_DEFAULT, name)` كخطة أخيرة.

ثم:

```rust
let glow_context = unsafe {
    glow::Context::from_loader_function(|name| {
        gl_loader::get_proc_address(name) as *const _
    })
};
*gl.borrow_mut() = Some(glow_context);

// في connect_render:
let fbo = unsafe { gl.get_parameter_i32(glow::DRAW_FRAMEBUFFER_BINDING) };
```

الملف الكامل موجود في `apps/nuvio-gtk4/src/gl_loader.rs`، ويُمرَّر `gl_loader::get_proc_address` أيضاً إلى `MpvGlContext::new`.

### 5.3 ملاحظات إلزامية- **الترتيب:** `mpv_create` → `set_option("vo","libmpv")` → `mpv_initialize` → `MpvGlContext::new` → `Player::load`.
- **الخيط:** كل استدعاءات `mpv_render_*` على خيط GTK الذي يملك سياق GL الحالي. أوامر التحكم (`execute`) على خيط عامل منفصل (انظر `PlayerSession`).
- **التحرير:** `MpvGlContext` قبل `Player` (أي قبل `mpv_terminate_destroy`).
- **`ADVANCED_CONTROL=0`** في المرحلة 1. تفعيله لاحقاً يتطلب ضمان عدم انتظار خيط الرسم لأي استدعاء mpv آخر.
- **`FLIP_Y=1`** هو الافتراضي لـ `GLArea`؛ إن ظهر الفيديو مقلوباً على توزيعة معينة، أضف متغير بيئة `NUVIO_GTK_FLIP_Y=0` كخطة تراجع.

---

## 6. الخطوة 3 — `open_headless` في `crates/nuvio-player/src/linux.rs`

### 6.1 إضافة المؤشر الخام في `mpv.rs`

```rust
impl Mpv {
    /// Raw `mpv_handle*` for the render API. Never free it manually.
    pub fn raw_handle(&self) -> *mut std::ffi::c_void {
        self.handle.cast()
    }
}
```

### 6.2 خيارات headless

```rust
fn headless_options(video: &VideoConfig) -> Vec<(String, String)> {
    let mut options = startup_options(video, "auto", "auto");
    options.retain(|(name, _)| {
        !matches!(
            name.as_str(),
            "vo" | "gpu-context" | "wid" | "force-window" | "background"
        )
    });
    let mut set = |k: &str, v: &str| options.push((k.to_string(), v.to_string()));
    set("vo", "libmpv");
    set("force-window", "no");
    set("background", "color");
    set("background-color", "#000000");
    set("hwdec", "auto-safe");
    set("gpu-hwdec-interop", "auto");
    set("video-timing-offset", "0.050");
    options
}
```

> لا تضع `gpu-context` مع `vo=libmpv`؛ السياق يأتي من `GLArea`.

### 6.3 دالة الفتح دون نافذة

```rust
impl Player {
    /// Opens mpv with `vo=libmpv` and no X11/Wayland surface.
    /// It does NOT load `request.url`: call `load()` after `MpvGlContext::new` succeeds.
    pub fn open_headless(
        api: Arc<MpvApi>,
        session: u64,
        request: &LoadRequest,
        sink: SnapshotSink,
    ) -> Result<Self, PlayerError> {
        let mpv = Arc::new(Mpv::create(api)?);
        for (name, value) in headless_options(&request.video) {
            mpv.set_option(&name, &value)?;
        }
        let headers = http_header_lines(&request.headers);
        if !headers.is_empty() {
            mpv.set_option_string_list("http-header-fields", &headers)?;
        }
        mpv.initialize()?;

        for &(id, name, format) in OBSERVED {
            mpv.observe(id, name, format)?;
        }

        let snapshot = Arc::new(Mutex::new(PlayerSnapshot {
            session,
            sub_visible: true,
            speed: 1.0,
            ..Default::default()
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let events = {
            let (mpv, stop, snapshot) = (mpv.clone(), stop.clone(), snapshot.clone());
            std::thread::Builder::new()
                .name("nuvio-mpv-events".into())
                .spawn(move || event_loop(mpv, stop, snapshot, sink))
                .map_err(|e| PlayerError::Mpv(format!("event thread: {e}")))?
        };

        let player = Self {
            mpv: Some(mpv),
            host_ptr: 0,
            host: 0,
            container: 0,
            stop,
            events: Some(events),
            snapshot,
            applied_style: Mutex::new(None),
            video_rect: Arc::new(Mutex::new(None)),
            video_holes: Arc::new(Mutex::new(Vec::new())),
            resize_mode: Mutex::new(ResizeMode::Fit),
            pip: Mutex::new(None),
            is_wayland: true, // no X11 container to destroy
            composited: AtomicBool::new(false),
            composite_stop: Mutex::new(None),
            composite: Mutex::new(None),
            composite_source: Mutex::new(0),
            overlay_xid: Mutex::new(0),
            alpha_ok: Arc::new(AtomicBool::new(false)),
            input_watcher: None,
            visuals: Mutex::new((Enhancement::Off, Picture::default())),
        };
        player.apply_subtitle_style(&SubtitleStyle::default())?;
        Ok(player)
    }

    pub fn raw_mpv_handle(&self) -> *mut std::ffi::c_void {
        self.mpv().raw_handle()
    }
}
```

### 6.4 حماية دوال GTK3

في `linux.rs`، ضع دوال GTK3 داخل `mod x11` تحت الميزة:

```rust
#[cfg(feature = "gtk3-embed")]
pub fn gtk_window_size(ptr: isize) -> (i32, i32) { /* ... */ }

#[cfg(not(feature = "gtk3-embed"))]
pub fn gtk_window_size(_ptr: isize) -> (i32, i32) { (0, 0) }
```

وكذلك `resize_video_area`, `xid_of`, `setup_video_area`. الأفضل:

```rust
#[cfg(feature = "gtk3-embed")]
pub fn open(/* ... */) -> Result<Self, PlayerError> { /* المسار القديم */ }
```

أي أن `Player::open` (بمسار `wid`) تصبح غير موجودة عند `default-features=false`. التطبيق الجديد يستخدم `open_headless` فقط.

### 6.5 تفعيل Anime4K على Linux

1. أضف الحقل:
   ```rust
   visuals: Mutex<(Enhancement, Picture)>,
   ```
2. استبدل أذرع `execute`:
   ```rust
   PlayerCommand::SetMotion { .. } => Ok(()), // المرحلة 3
   PlayerCommand::SetEnhancement { enhancement } => {
       let picture = self.visuals.lock().expect("visuals").1;
       self.apply_visuals(*enhancement, picture)
   }
   PlayerCommand::SetPicture { picture } => {
       let enhancement = self.visuals.lock().expect("visuals").0;
       self.apply_visuals(enhancement, *picture)
   }
   PlayerCommand::SetCompare { .. } => Ok(()), // المرحلة 3
   ```
3. الدالة:
   ```rust
   fn apply_visuals(&self, enhancement: Enhancement, picture: Picture) -> Result<(), PlayerError> {
       let mpv = self.mpv();
       mpv.command(&["change-list", "glsl-shaders", "clr", ""])?;
       for name in ["deband", "brightness", "contrast", "saturation", "gamma", "hue"] {
           mpv.set_property(name, if name == "deband" { "no" } else { "0" })?;
       }
       match enhancement {
           Enhancement::Movies => {
               for (name, value) in crate::visuals::MOVIES {
                   mpv.set_property(name, value)?;
               }
           }
           Enhancement::Off => {}
           _ => {
               let lines = mpv.get_i64("height");
               let list = crate::picture::chain(&picture, enhancement.weight(), lines);
               for file in crate::visuals::write_shaders(&list)
                   .map_err(|e| PlayerError::Mpv(format!("shader file: {e}")))?
               {
                   mpv.command(&["change-list", "glsl-shaders", "append", &file])?;
               }
           }
       }
       if let Some(values) = picture.debanding() {
           for (name, value) in values {
               mpv.set_property(name, value)?;
           }
       }
       for (name, value) in picture.colors() {
           if value != 0 {
               mpv.set_property_f64(name, value as f64)?;
           }
       }
       *self.visuals.lock().expect("visuals") = (enhancement, picture);
       Ok(())
   }
   ```
4. في `PlayerSnapshot` المحدّث داخل `event_loop`، انسخ `enhancement`/`picture` من الحالة عند كل إرسال (أو اتركها للـ UI).

**اختبار:** بعد التشغيل، يجب أن يعيد `mpv.get_string("glsl-shaders")` مسارات غير فارغة عند اختيار Anime4K.

---

## 7. الخطوة 4 — تطبيق GTK4 الجديد

### 7.1 `apps/nuvio-gtk4/src/main.rs`

```rust
mod app;
mod gtk_ui;
mod player_service;

fn main() -> glib::ExitCode {
    let app = gtk4::Application::builder()
        .application_id("com.nuvio.astra.gtk")
        .build();
    app.connect_startup(|_| gtk_ui::load_css());
    app.connect_activate(app::activate);
    app.run()
}
```

### 7.2 `apps/nuvio-gtk4/src/gtk_ui/mod.rs`

```rust
pub mod player;

use gtk4::prelude::*;

pub fn load_css() {
    let provider = gtk4::CssProvider::new();
    provider.load_from_string(include_str!("style.css"));
    let display = gdk4::Display::default().expect("no GDK display");
    gtk4::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}
```

### 7.3 `apps/nuvio-gtk4/src/player_service.rs`

```rust
//! Owns the mpv core and serialises control calls on a worker thread.
//! The GTK thread only calls `render` on the GL context.

use nuvio_player::mpv::{MpvApi, SnapshotSink};
use nuvio_player::{LoadRequest, Player, PlayerCommand};
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;

enum Control {
    Command(PlayerCommand),
    Load(LoadRequest),
    Stop,
}

pub struct PlayerSession {
    player: Arc<Player>,
    tx: Sender<Control>,
    worker: Option<JoinHandle<()>>,
}

impl PlayerSession {
    pub fn open(
        api: Arc<MpvApi>,
        session: u64,
        request: &LoadRequest,
        sink: SnapshotSink,
    ) -> Result<Self, String> {
        let player = Arc::new(
            Player::open_headless(api, session, request, sink).map_err(|e| e.to_string())?,
        );
        let (tx, rx) = mpsc::channel();
        let worker_player = player.clone();
        let worker = std::thread::Builder::new()
            .name("nuvio-gtk-control".into())
            .spawn(move || {
                while let Ok(message) = rx.recv() {
                    match message {
                        Control::Command(command) => {
                            if let Err(error) = worker_player.execute(&command) {
                                eprintln!("[gtk4] player command: {error}");
                            }
                        }
                        Control::Load(request) => {
                            if let Err(error) = worker_player.load(&request) {
                                eprintln!("[gtk4] load: {error}");
                            }
                        }
                        Control::Stop => break,
                    }
                }
            })
            .map_err(|e| e.to_string())?;

        Ok(Self {
            player,
            tx,
            worker: Some(worker),
        })
    }

    pub fn player(&self) -> &Arc<Player> {
        &self.player
    }

    pub fn send(&self, command: PlayerCommand) {
        let _ = self.tx.send(Control::Command(command));
    }

    pub fn load(&self, request: LoadRequest) {
        let _ = self.tx.send(Control::Load(request));
    }

    pub fn shutdown(mut self) {
        let _ = self.tx.send(Control::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        // `player` drops here; RenderContext must already be detached.
    }
}
```

> تحقق من `Player: Send + Sync` عند البناء. إن لم يكن، استخدم `Mutex<Player>` داخل الخيط العامل بدلاً من `Arc`.

### 7.4 `apps/nuvio-gtk4/src/gtk_ui/player.rs` — الهيكل الكامل

الملف طويل؛ هذه هي الأجزاء الحرجة التي يجب أن يلتزم بها التنفيذ:

```rust
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, EventControllerKey, EventControllerMotion, GestureClick,
    GLArea, Label, Orientation, Overlay, Popover, Revealer, RevealerTransitionType, Scale,
    ScrolledWindow, Spinner,
};
use nuvio_player::render_gl::MpvGlContext;
use nuvio_player::{Enhancement, PlayerCommand, PlayerSnapshot, Track};
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

struct PendingAttach {
    lib: PathBuf,
    handle: *mut c_void,
    on_ready: Box<dyn FnOnce()>,
}

#[derive(Clone)]
pub struct FullPlayerWidget {
    pub root: Overlay,
    gl_area: GLArea,
    title_label: Label,
    play_btn: Button,
    timeline: Scale,
    time_label: Label,
    volume_scale: Scale,
    mute_btn: Button,
    spinner: Spinner,
    error_label: Label,
    audio_list: GtkBox,
    sub_list: GtkBox,
    gl_ctx: Rc<RefCell<Option<MpvGlContext>>>,
    pending: Rc<RefCell<Option<PendingAttach>>>,
    snapshots: Rc<RefCell<Option<mpsc::Receiver<PlayerSnapshot>>>>,
    last_tracks: Rc<RefCell<Vec<Track>>>,
    seeking: Rc<Cell<bool>>,
    on_command: Rc<dyn Fn(PlayerCommand)>,
    on_close: Rc<dyn Fn()>,
}
```

#### 7.4.1 إنشاء `GLArea` وربط Render

```rust
let gl_area = GLArea::new();
gl_area.set_hexpand(true);
gl_area.set_vexpand(true);
gl_area.set_auto_render(false); // we drive frames from mpv's callback
gl_area.set_has_depth_buffer(false);
gl_area.set_has_stencil_buffer(false);

let gl_ctx: Rc<RefCell<Option<MpvGlContext>>> = Rc::new(RefCell::new(None));
let pending: Rc<RefCell<Option<PendingAttach>>> = Rc::new(RefCell::new(None));
let needs_render = Arc::new(AtomicBool::new(false));

{
    let gl_ctx = gl_ctx.clone();
    let pending = pending.clone();
    let needs_render = needs_render.clone();
    let error_label = error_label.clone();
    gl_area.connect_realize(move |area| {
        let Some(pending) = pending.borrow_mut().take() else {
            return;
        };
        if !area.make_current() {
            error_label.set_text("فشل إنشاء سياق OpenGL");
            return;
        }
        let resolver = |name: &str| gl_loader::get_proc_address(name);
        match MpvGlContext::new(&pending.lib, pending.handle, resolver) {
            Ok(mut context) => {
                let flag = needs_render.clone();
                context.set_update_callback(move || {
                    flag.store(true, Ordering::Release);
                });
                *gl_ctx.borrow_mut() = Some(context);
                (pending.on_ready)();
                area.queue_render();
            }
            Err(error) => {
                error_label.set_text(&format!("تعذّر تشغيل mpv: {error}"));
                error_label.set_visible(true);
            }
        }
    });
}

{
    let gl_ctx = gl_ctx.clone();
    gl_area.connect_unrealize(move |area| {
        let _ = area.make_current();
        // Dropping the render context here is required before the mpv core dies.
        *gl_ctx.borrow_mut() = None;
    });
}

{
    let gl_ctx = gl_ctx.clone();
    let gl = gl.clone(); // Rc<RefCell<Option<glow::Context>>>
    gl_area.connect_render(move |area, _context| {
        if let Some(gl) = gl.borrow().as_ref() {
            unsafe {
                gl.clear_color(0.0, 0.0, 0.0, 1.0);
                gl.clear(glow::COLOR_BUFFER_BIT);
            }
            if let Some(context) = gl_ctx.borrow().as_ref() {
                let scale = area.scale_factor();
                let width = (area.width() * scale).max(1);
                let height = (area.height() * scale).max(1);
                let fbo = unsafe { gl.get_parameter_i32(glow::DRAW_FRAMEBUFFER_BINDING) };
                if let Err(error) = context.render(fbo, width, height) {
                    eprintln!("[gtk4] render: {error}");
                }
            }
        }
        glib::Propagation::Stop
    });
}

// mpv calls the update callback from its own thread. Poll a flag on the GTK thread.
{
    let needs_render = needs_render.clone();
    let gl_area = gl_area.clone();
    glib::timeout_add_local(Duration::from_millis(16), move || {
        if needs_render.swap(false, Ordering::AcqRel) {
            if gl_area.is_realized() {
                gl_area.queue_render();
            }
        }
        glib::ControlFlow::Continue
    });
}
```

#### 7.4.2 شريط التقديم (بدون قفزات)

```rust
let timeline = Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 1.0);
timeline.add_css_class("timeline-scale");
timeline.set_draw_value(false);
timeline.set_hexpand(true);

let seeking = Rc::new(Cell::new(false));
let drag = GestureClick::new();
{
    let seeking = seeking.clone();
    drag.connect_pressed(move |_, _, _, _| seeking.set(true));
}
{
    let seeking = seeking.clone();
    let timeline_c = timeline.clone();
    let command = on_command.clone();
    drag.connect_released(move |_, _, _, _| {
        seeking.set(false);
        command(PlayerCommand::Seek {
            seconds: timeline_c.value(),
            relative: false,
        });
    });
}
timeline.add_controller(drag);
```

في `update_snapshot`:

```rust
if snapshot.duration > 0.0 {
    self.timeline.set_range(0.0, snapshot.duration);
    if !self.seeking.get() {
        self.timeline.set_value(snapshot.time_pos.min(snapshot.duration));
    }
}
```

#### 7.4.3 المسارات

```rust
fn rebuild_tracks(
    list: &GtkBox,
    tracks: &[Track],
    kind: &str,
    include_off: bool,
    on_select: Rc<dyn Fn(String)>,
) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
    if include_off {
        let button = Button::with_label("إيقاف");
        let select = on_select.clone();
        button.connect_clicked(move |_| select("no".into()));
        list.append(&button);
    }
    for track in tracks.iter().filter(|track| track.kind == kind) {
        let title = track
            .title
            .clone()
            .or_else(|| track.lang.clone())
            .unwrap_or_else(|| format!("{}", track.id));
        let label = if track.selected {
            format!("✓ {title}")
        } else {
            title
        };
        let button = Button::with_label(&label);
        button.add_css_class("track-row");
        let id = track.id.to_string();
        let select = on_select.clone();
        button.connect_clicked(move |_| select(id.clone()));
        list.append(&button);
    }
}
```

في `update_snapshot`، أعد البناء فقط عند تغيّر `tracks`:

```rust
if self.last_tracks.borrow().as_slice() != snapshot.tracks.as_slice() {
    *self.last_tracks.borrow_mut() = snapshot.tracks.clone();
    self.rebuild_audio_and_subtitles();
}
```

#### 7.4.4 Auto-hide + المؤشر

```rust
let hide_timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
let motion = EventControllerMotion::new();
{
    let top = top_revealer.clone();
    let bottom = bottom_revealer.clone();
    let root_c = root.clone();
    let timer = hide_timer.clone();
    motion.connect_motion(move |_, _, _| {
        top.set_reveal_child(true);
        bottom.set_reveal_child(true);
        root_c.set_cursor_from_name(Some("default"));
        if let Some(id) = timer.borrow_mut().take() {
            id.remove();
        }
        let top = top.clone();
        let bottom = bottom.clone();
        let root_c = root_c.clone();
        let timer_c = timer.clone();
        let id = glib::timeout_add_local_once(Duration::from_secs(3), move || {
            top.set_reveal_child(false);
            bottom.set_reveal_child(false);
            root_c.set_cursor_from_name(Some("none"));
            *timer_c.borrow_mut() = None;
        });
        *timer.borrow_mut() = Some(id);
    });
}
root.add_controller(motion);
```

#### 7.4.5 لوحة الأخطاء + Buffering

```rust
let spinner = Spinner::new();
spinner.set_visible(false);
spinner.set_size_request(48, 48);

let error_label = Label::new(None);
error_label.add_css_class("error-panel");
error_label.set_visible(false);
error_label.set_wrap(true);
error_label.set_max_width_chars(60);
```

في `update_snapshot`:

```rust
self.spinner.set_visible(snapshot.buffering && snapshot.loaded && !snapshot.paused && snapshot.error.is_none());
self.spinner.start();
if let Some(error) = snapshot.error.as_deref() {
    self.error_label.set_text(error);
    self.error_label.set_visible(true);
} else {
    self.error_label.set_visible(false);
}
```

#### 7.4.6 ربط `attach_mpv` و `detach_mpv`

```rust
impl FullPlayerWidget {
    pub fn attach_mpv(&self, lib: PathBuf, handle: *mut c_void, on_ready: impl FnOnce() + 'static) {
        *self.pending.borrow_mut() = Some(PendingAttach {
            lib,
            handle,
            on_ready: Box::new(on_ready),
        });
        if self.gl_area.is_realized() {
            // Triggers `connect_realize`? No: realize already happened; attach directly.
            self.try_attach_now();
        }
    }

    fn try_attach_now(&self) {
        let Some(pending) = self.pending.borrow_mut().take() else {
            return;
        };
        if !self.gl_area.make_current() {
            self.error_label.set_text("تعذّر جعل سياق OpenGL الحالي");
            self.error_label.set_visible(true);
            return;
        }
        let resolver = |name: &str| gl_loader::get_proc_address(name);
        match MpvGlContext::new(&pending.lib, pending.handle, resolver) {
            Ok(mut context) => {
                let needs_render = self.needs_render.clone();
                context.set_update_callback(move || {
                    needs_render.store(true, Ordering::Release);
                });
                *self.gl_ctx.borrow_mut() = Some(context);
                (pending.on_ready)();
                self.gl_area.queue_render();
            }
            Err(error) => {
                self.error_label.set_text(&format!("تعذّر تشغيل mpv: {error}"));
                self.error_label.set_visible(true);
            }
        }
    }

    pub fn detach_mpv(&self) {
        if self.gl_area.is_realized() {
            let _ = self.gl_area.make_current();
        }
        *self.pending.borrow_mut() = None;
        *self.gl_ctx.borrow_mut() = None; // Drop frees mpv_render_context
    }

    pub fn push_snapshots(&self, receiver: mpsc::Receiver<PlayerSnapshot>) {
        *self.snapshots.borrow_mut() = Some(receiver);
    }
}
```

> يجب إضافة `needs_render: Arc<AtomicBool>` إلى حقول `FullPlayerWidget` بدلاً من إنشائه محلياً فقط. وفي `connect_realize` استخدم نفس الحقل.

#### 7.4.7 مؤقت الـ Snapshots

```rust
let this = Self { /* ... */ };
{
    let this = this.clone();
    glib::timeout_add_local(Duration::from_millis(100), move || {
        let mut latest = None;
        if let Some(receiver) = this.snapshots.borrow().as_ref() {
            while let Ok(snapshot) = receiver.try_recv() {
                latest = Some(snapshot);
            }
        }
        if let Some(snapshot) = latest {
            this.update_snapshot(&snapshot);
        }
        glib::ControlFlow::Continue
    });
}
this
```

#### 7.4.8 اختصارات لوحة المفاتيح

```rust
let key = EventControllerKey::new();
let command = on_command.clone();
let close = on_close.clone();
let root_key = root.clone();
key.connect_key_pressed(move |_, key, _, _| match key {
    gdk4::Key::space | gdk4::Key::k => {
        command(PlayerCommand::TogglePause);
        glib::Propagation::Stop
    }
    gdk4::Key::Left | gdk4::Key::j => {
        command(PlayerCommand::Seek { seconds: -10.0, relative: true });
        glib::Propagation::Stop
    }
    gdk4::Key::Right | gdk4::Key::l => {
        command(PlayerCommand::Seek { seconds: 10.0, relative: true });
        glib::Propagation::Stop
    }
    gdk4::Key::Up => {
        // volume handled by the widget's current slider value
        glib::Propagation::Proceed
    }
    gdk4::Key::m => {
        command(PlayerCommand::SetMute { mute: true });
        glib::Propagation::Stop
    }
    gdk4::Key::f | gdk4::Key::F => {
        if let Some(window) = root_key.root().and_then(|r| r.downcast::<gtk4::Window>().ok()) {
            if window.is_fullscreen() { window.unfullscreen(); } else { window.fullscreen(); }
        }
        glib::Propagation::Stop
    }
    gdk4::Key::Escape => {
        close();
        glib::Propagation::Stop
    }
    _ => glib::Propagation::Proceed,
});
root.add_controller(key);
```

### 7.5 `apps/nuvio-gtk4/src/app.rs`

```rust
use crate::gtk_ui::player::FullPlayerWidget;
use crate::player_service::PlayerSession;
use gtk4::prelude::*;
use gtk4::{Application, ApplicationWindow, Box as GtkBox, Button, FileDialog, Label, Orientation, Stack, StackTransitionType};
use nuvio_player::mpv::{MpvApi, SnapshotSink};
use nuvio_player::{LoadRequest, PlayerSnapshot, VideoConfig};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

pub struct App {
    window: ApplicationWindow,
    stack: Stack,
    player_widget: FullPlayerWidget,
    api: RefCell<Option<Arc<MpvApi>>>,
    session: Rc<RefCell<Option<PlayerSession>>>,
    session_counter: Cell<u64>,
    video: RefCell<VideoConfig>,
}

pub fn activate(app: &Application) {
    let window = ApplicationWindow::builder()
        .application(app)
        .title("Nuvio Astra")
        .default_width(1280)
        .default_height(760)
        .build();
    window.add_css_class("app-root");

    let stack = Stack::new();
    stack.set_transition_type(StackTransitionType::Crossfade);
    stack.set_transition_duration(180);

    // Phase 1 shell (Phase 2 replaces it with the real sidebar/home).
    let shell = GtkBox::new(Orientation::Vertical, 12);
    shell.add_css_class("shell");
    let welcome = Label::new(Some("Nuvio Astra — GTK4 Native (Phase 1)"));
    welcome.add_css_class("screen-title");
    let open = Button::with_label("فتح فيديو…");
    open.add_css_class("primary");
    shell.append(&welcome);
    shell.append(&open);

    let session = Rc::new(RefCell::new(None));
    let player_widget = FullPlayerWidget::new(
        {
            let session = session.clone();
            move |command| {
                if let Some(player) = session.borrow().as_ref() {
                    player.send(command);
                }
            }
        },
        {
            let stack = stack.clone();
            let session = session.clone();
            move || {
                stack.set_visible_child_name("shell");
                if let Some(player) = session.borrow_mut().take() {
                    player.shutdown();
                }
            }
        },
    );

    stack.add_named(&shell, Some("shell"));
    stack.add_named(&player_widget.root, Some("player"));
    window.set_child(Some(&stack));

    let app_state = Rc::new(App {
        window: window.clone(),
        stack: stack.clone(),
        player_widget: player_widget.clone(),
        api: RefCell::new(None),
        session,
        session_counter: Cell::new(0),
        video: RefCell::new(VideoConfig::default()),
    });

    {
        let state = app_state.clone();
        open.connect_clicked(move |_| {
            let dialog = FileDialog::new();
            let window = state.window.clone();
            let state = state.clone();
            dialog.open(Some(&window), None::<&gio::File>, None::<&gio::Cancellable>, move |result| {
                if let Ok(file) = result {
                    if let Some(path) = file.path() {
                        if let Err(error) = state.play_file(path) {
                            eprintln!("[gtk4] open: {error}");
                        }
                    }
                }
            });
        });
    }

    window.connect_close_request({
        let state = app_state.clone();
        move |_| {
            state.close_player();
            glib::Propagation::Proceed
        }
    });

    window.present();

    // Optional automated test entry: NUVIO_GTK_TEST_FILE=/path/clip.mp4
    if let Some(path) = std::env::var_os("NUVIO_GTK_TEST_FILE").map(PathBuf::from) {
        let state = app_state.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
            let _ = state.play_file(path);
        });
    }
}

impl App {
    fn api(&self) -> Result<Arc<MpvApi>, String> {
        if let Some(api) = self.api.borrow().as_ref() {
            return Ok(api.clone());
        }
        let path = nuvio_player::locate_libmpv()
            .ok_or_else(|| "libmpv.so.2 not found (set NUVIO_LIBMPV)".to_string())?;
        let api = MpvApi::load(&path).map_err(|e| e.to_string())?;
        *self.api.borrow_mut() = Some(api.clone());
        Ok(api)
    }

    fn play_file(&self, path: PathBuf) -> Result<(), String> {
        self.close_player();
        let api = self.api()?;
        let session_id = self.session_counter.get() + 1;
        self.session_counter.set(session_id);

        let request = LoadRequest {
            url: format!("file://{}", path.display()),
            headers: Vec::new(),
            start_seconds: 0.0,
            paused: false,
            video: self.video.borrow().clone(),
            audio_url: None,
        };

        let (tx, rx) = std::sync::mpsc::channel::<PlayerSnapshot>();
        let sink: SnapshotSink = Arc::new(move |snapshot| {
            let _ = tx.send(snapshot.clone());
        });

        let player = PlayerSession::open(api.clone(), session_id, &request, sink)?;
        let handle = player.player().raw_mpv_handle();
        let lib = api.path.clone();

        self.player_widget.push_snapshots(rx);
        self.player_widget.title_label_set(&path.file_name().unwrap_or_default().to_string_lossy());
        let session_slot = self.session.clone();
        let request_for_load = request.clone();
        *session_slot.borrow_mut() = Some(player);

        self.stack.set_visible_child_name("player");

        let session_slot_ready = session_slot.clone();
        self.player_widget.attach_mpv(lib, handle, move || {
            if let Some(player) = session_slot_ready.borrow().as_ref() {
                player.load(request_for_load);
            }
        });
        Ok(())
    }

    pub fn close_player(&self) {
        self.player_widget.detach_mpv();
        if let Some(player) = self.session.borrow_mut().take() {
            player.shutdown();
        }
    }
}
```

> `FullPlayerWidget` يحتاج `needs_render` و `title_label_set`، وأن `App` يبقى حياً طوال عمر النافذة (استخدم `Rc` في `connect_*` كما في المثال).

---

## 8. الخطوة 5 — الهوية البصرية `style.css`

```css
window, .app-root {
    background-color: #0d0e12;
    color: #f1f2f5;
    font-family: "Inter", "Segoe UI", system-ui, sans-serif;
    font-size: 14px;
}

.shell {
    padding: 24px;
}

.screen-title {
    font-size: 24px;
    font-weight: 700;
    color: #e6fbfd;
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
    transition: background-color 150ms ease, color 150ms ease;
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

.track-row {
    background: transparent;
    border: none;
    border-radius: 8px;
    padding: 8px 12px;
    color: #e6fbfd;
}

.track-row:hover {
    background-color: rgba(47, 231, 242, 0.12);
}

.error-panel {
    background-color: rgba(90, 10, 10, 0.85);
    border: 1px solid rgba(255, 120, 120, 0.4);
    border-radius: 10px;
    padding: 14px 18px;
    color: #ffe8e8;
}
```

---

## 9. الخطوة 6 — مزامنة الترجمة بالصوت

- `nuvio_app::audio_sync::sync_by_ear` جاهزة بعد النقل.
- زر «مزامنة بالصوت» يقرأ:
  - `url` و`headers` من الطلب الحالي (يُخزَّن في `App` عند التشغيل).
  - `target` من ملف الترجمة المحمّل: `nuvio_core::autosync::parse_cues`.
  - `duration` و`now` من `PlayerSnapshot`.
- شغّل العملية في `std::thread`، وحدّث `ProgressBar` عبر `glib::MainContext` أو مؤقت، ثم أرسل:
  ```rust
  PlayerCommand::SetSubtitleDelay { ms: (found.shift * 1000.0).round() as i64 }
  ```
  وإن وُجد تغيير سرعة، طبّقه على mpv (`speed` للفيديو) أو على الترجمة حسب `AudioMatch`.
- زر الإلغاء يرفع `AtomicBool` (موجود في `audio_sync` API).

> في المرحلة 1، يمكن أن يعمل الزر على الملفات المحلية والترجمات المحمّلة يدوياً. جلب الترجمة من الإضافات يصل مع `nuvio-app` في المرحلة 2/3.

---

## 10. الاختبارات وبوابات القبول

### 10.1 بناء

```bash
cd apps/nuvio-gtk4
cargo fmt --check
cargo clippy -- -D warnings
cargo build --release
```

### 10.2 لا GTK3/WebKit

```bash
ldd target/release/nuvio-gtk4 | grep -E 'gtk-3|webkit2gtk' && exit 1 || echo "OK"
```

### 10.3 مصفوفة التشغيل

| السيناريو | Wayland | X11/XWayland |
|---|---|---|
| ظهور الفيديو | مطلوب | مطلوب |
| تغيير الحجم | مطلوب | مطلوب |
| ملء الشاشة | مطلوب | مطلوب |
| صوت/ترجمة | مطلوب | مطلوب |
| Anime4K | مطلوب | مطلوب |
| إغلاق ثم إعادة فتح 5 مرات | بلا انهيار | بلا انهيار |
| `hwdec-current` | إن دعمه الجهاز | إن دعمه الجهاز |

### 10.4 اختبار الدورة الحياتية

1. افتح فيديو.
2. انتظر 10 ثوانٍ.
3. أغلق المشغل.
4. تحقق من السجل:
   - لا `mpv_render_context_render` بعد `free`.
   - لا `mpv_terminate_destroy` قبل `free`.
5. كرر 5 مرات؛ راقب RSS و`fd` (`ls /proc/<pid>/fd | wc -l`).

### 10.5 اختبار الأنيمي

```bash
NUVIO_GTK_TEST_FILE=/path/anime.mkv cargo run --release
```

ثم من القائمة اختر Anime4K، وتحقق:

```bash
# داخل اللعبة أو عبر سجل التشخيص
mpv get_property glsl-shaders
```

يجب أن يحتوي مسارات `Anime4K_*.glsl`.

---

## 11. المخاطر والتخفيف

| الخطر | التخفيف |
|---|---|
| `GLArea` FBO ليس 0 | استعلام `DRAW_FRAMEBUFFER_BINDING` قبل كل رسم |
| فيديو مقلوب | `FLIP_Y=1` + متغير بيئة للتبديل |
| وميض أسود عند الفتح | `GLArea` أسود + `Revealer` للواجهة |
| تسريب RenderContext | `Drop` مرتب + `detach` قبل `Player` |
| تعارض GTK3/GTK4 | حزمة مستقلة + فحص `ldd` |
| mpv يجمّد GTK | `BLOCK_FOR_TARGET_TIME=0` + أوامر على خيط عامل |
| فشل hardware decode على Wayland | إضافة `MPV_RENDER_PARAM_WL_DISPLAY` في 1.5 (انظر أدناه) |
| Anime4K ثقيل | لا تُفعّل تلقائياً؛ القائمة يدوية |

### 11.1 تحسين Hardware decode على Wayland/X11 (متابعة 1.5)

عند الحاجة إلى `vaapi`/`nvdec` مع تمرير النسيج، أضف إلى `render_gl` معاملات العرض:

- X11: `MPV_RENDER_PARAM_X11_DISPLAY` (8) بمؤشر `Display*` من `gdk4_x11_sys::gdk_x11_display_get_xdisplay`.
- Wayland: `MPV_RENDER_PARAM_WL_DISPLAY` (9) بمؤشر `wl_display*` من `gdk4_wayland_sys::gdk_wayland_display_get_wl_display`.

لا تفعل ذلك في المرحلة 1 الأساسية قبل نجاح النسخ البرمجي؛ أضفه كخطوة مستقلة مع اختبار `hwdec-current`.

---

## 12. المرحلة 2 — ما يجب تجهيزه الآن

قبل شاشة Home، أنشئ في `crates/nuvio-app`:

```rust
pub struct AppCore {
    pub client: nuvio_core::client::AddonClient,
    pub store: nuvio_store::nextgen::AppStore,
    pub streams: StreamCache,
    pub progress: ProgressTracker,
    pub account: Arc<nuvio_sync::Engine>,
    pub p2p: Arc<nuvio_p2p::P2pService>,
    // ... بقية الحقول المستقلة عن Tauri
}

pub enum AppEvent {
    PlayerState(nuvio_player::PlayerSnapshot),
    LibraryChanged,
    PlayerClosed,
    DeepLink(Vec<String>),
}

pub trait EventSink: Send + Sync {
    fn emit(&self, event: AppEvent);
}
```

ثم:

- انقل `services/*` و`streams.rs` و`playlists.rs` و`sources.rs` و`tmdb.rs` و`mdblist.rs` و`simkl.rs` و`debrid.rs` و`discord.rs` تدريجياً.
- اترك أوامر Tauri كأغلفة رقيقة:
  ```rust
  #[tauri::command]
  async fn home_rows(state: State<'_, AppState>) -> Result<HomeView, String> {
      nuvio_app::home::rows(&state.core).await
  }
  ```
- استبدل `Emitter` بـ `EventSink` في الخدمات.
- أضف `GtkEventSink` في `nuvio-gtk4` يوزّع على `glib::MainContext`.

هذا يضمن أن شاشات GTK4 تستدعي نفس الكود الذي يستدعيه Tauri، فلا تُفقد أي ميزة جديدة (`simkl`, `tmdb`, `mdblist`, `playlists`, `sources`, `discord`, `debrid`).

---

## 13. المرحلة 3 و4 — ملخص الربط

### 13.1 التفاصيل والمصادر

- `gtk_ui/screens/details.rs` ← `nuvio_app::meta::details` + `mdblist::ratings` + `trailer::resolve`.
- `gtk_ui/components/streams_dialog.rs` ← `streams::search` + `debrid::resolve` + `p2p::prepare` + `badges::Rules`.
- `gtk_ui/screens/tmdb_entity.rs` ← `tmdb::entity` + `tmdb::titles`.
- `gtk_ui/screens/search.rs` و`library.rs` ← `search` + `library` + `progress`.

### 13.2 البث المباشر والإعدادات

- `gtk_ui/screens/livetv.rs`: `GtkPaned` بثلاثة أعمدة + `epg::guide` + `matches::view`.
- `M3uDialog` ← `playlists::m3u_list/add/remove` + `services::m3u`.
- `gtk_ui/screens/settings.rs`: `GtkStackSidebar` أو `GtkListBox` للوحات:
  - Addons (`manage::addons_*`)
  - Plugins (`plugins::*`)
  - Collections (`collections_*`)
  - Debrid (`debrid::settings_*`)
  - Tracking (`trakt::*`, `simkl::*`, `mdblist::*`)
  - Controls (`ControlsSettings` → `nuvio-store` settings)
  - Discord (`discord::*`)

### 13.3 التغليف

- `build-appimage.sh`: اعتماديات `libgtk-4-1`, `libmpv2` فقط (لا libepoxy؛ التحميل عبر `glow`).
- `build-deb.sh`: `Depends: libgtk-4-1, libmpv2`.
- لا `webkit2gtk`.
- أضف `THIRD_PARTY_NOTICES` لـ GTK4/libmpv/glow.

---

## 14. قائمة مهام المرحلة 1 (Checklist)

- [ ] إنشاء `crates/nuvio-app` ونقل `audio_sync.rs` (4.5–4.6).
- [ ] عزل GTK3 في `nuvio-player` خلف `gtk3-embed` (4.2–4.3).
- [ ] إضافة `visuals.rs` وتوحيد `Enhancement`/`Motion`/`Picture` (4.4).
- [ ] إضافة `render_gl.rs` (5).
- [ ] إضافة `Mpv::raw_handle` و`Player::open_headless` و`raw_mpv_handle` (6).
- [ ] فصل `load` عن الفتح، والتحميل بعد نجاح GL (6.3، 7.5).
- [ ] إنشاء `apps/nuvio-gtk4` (Cargo + main + style) (4.7، 7).
- [ ] `FullPlayerWidget`: GLArea + Overlay + Revealer + شريط التقديم (7.4).
- [ ] قوائم الصوت/الترجمة + فلاتر Anime4K + auto-hide (7.4).
- [ ] مزامنة الصوت بالصوت (9).
- [ ] إغلاق/إعادة فتح آمن (10.4).
- [ ] فحص `ldd` لغياب GTK3/WebKit (10.2).
- [ ] توثيق النتائج في `gtk4-migration/PHASE1_RESULTS.md`.

---

## 15. أوامر التنفيذ

```bash
# من جذر المشروع الجديد (Linux/WSL)
cd /mnt/d/opencode/NuvioAstragtk4     # أو: cd "D:/opencode/NuvioAstragtk4"

# 1) النواة المشتركة
cargo test -p nuvio-app
cargo build -p nuvio-player --features gtk4-render

# 2) التطبيق الجديد (Linux فقط)
cd apps/nuvio-gtk4
cargo run --release

# 3) اختبار ملف
NUVIO_GTK_TEST_FILE=/path/clip.mp4 cargo run --release

# 4) فحص الاعتماديات
ldd target/release/nuvio-gtk4 | grep -E 'gtk-3|webkit2gtk' || echo OK
```

> **تحذير:** لا تشغّل أوامر البناء من `D:\opencode\NuvioAstra`؛ هذا المشروع القديم. كل العمل في `D:\opencode\NuvioAstragtk4`.

---

## 16. قرار نهائي

- **نعم** لبرنامج GTK4 أصلي في `apps/nuvio-gtk4`.
- **لا** لإضافة GTK4 إلى حزمة Tauri نفسها.
- **نعم** لجسر `mpv_render_context` داخل `gtk4::GLArea`.
- **لا** لاستخدام `wid` أو `XShape` في المسار الجديد.
- **نعم** للحفاظ على المسار القديم خلف ميزة، حتى تنجح المرحلة 1 وتُثبت البوابة.
