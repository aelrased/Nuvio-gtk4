# خطة تشغيل `nuvio-gtk4` على ويندوز (بناء وتشغيل محلي)

**الهدف:** نخلي تطبيق GTK4 (`apps/nuvio-gtk4`) يتبنى ويشتغل محلياً على Windows x64، من غير ما يتغير سلوكه أو كوده على Linux.

**خارج النطاق:** تغليف/installer، توقيع، تطبيق Tauri (`nuvio-desktop`)، محرّك P2P.
**ملاحظة:** محرّك Usenet على ويندوز **داخل النطاق** — `build.rs` يكتشف الـ target ويحمّل `vyse-usenet-windows-amd64.zip`.

**مرجع قديم (للقراءة فقط):** `D:\opencode\NuvioAstra` هو فرع GTK3/Tauri القديم. مش محتاجينه في الخطة دي: الـ crates المشتركة ووثائق `docs/` موجودة هنا أصلاً، و`player.rs`/`win.rs` بتاع ويندوز مطابقان، واللي اتشال من `enhance.rs` نقلناه لـ `levels.rs`/`picture.rs`. بيرجع له بس لو احتجنا نراجع سلوك Win32/D3D11 الأصلي (`wid`، display-sync، مسارات الـ shader).

**قاعدة "ما نأثرش على اللينكس":**
1. البناء على ويندوز بي command line target بس: `--target x86_64-pc-windows-gnu` — مفيش `.cargo/config.toml` عام يغيّر الهدف الافتراضي.
2. كل كود ويندوز جديد يندرج تحت `#[cfg(windows)]`، وكود لينكس الحالي يتحط تحت `#[cfg(unix)]` **من غير تعديل منطقه**.
3. `apps/nuvio-gtk4` يفضل حزمة مستقلة (`[workspace]` جوّه `Cargo.toml`) — الـ workspace الأم وتطبيق Tauri ما يتلمسوش.
4. في نهاية الخطة فيه "بوابة رجوع لينكس" إلزامية.

---

## 0. الوضع الحالي (من قراءة الكود)

| النقطة | الحالة |
|---|---|
| `apps/nuvio-gtk4/Cargo.toml` | حزمة مستقلة، GTK4 + glow + libloading، بتستورد `nuvio-player` بـ `default-features = false, features = ["gtk4-render"]` |
| `nuvio-player` على ويندوز | عنده backend كامل Win32/D3D11 (`player.rs`, `win.rs`, `enhance.rs`) بس **`open()` فقط** اللي محتاج `host_hwnd` |
| المطلوب من GTK4 | `Player::open_headless()` (`player_service.rs:30`) و`raw_mpv_handle()` (`app.rs:1912`, `preview_player.rs:342`) — دول موجودين في `linux.rs` بس، مش في `player.rs` |
| `render_gl` | `lib.rs:15` مقيّد بـ `#[cfg(all(target_os = "linux", feature = "gtk4-render"))]` → مش موجود على ويندوز رغم إن GTK4 بيستورده |
| `gl_loader.rs` | يستخدم `libEGL.so.1` + `libGL.so.1` + `libc::dlsym` — يونكس فقط |
| `build.rs` | كان بيحمّل `vyse-usenet-linux-*.zip`؛ على `x86_64-pc-windows-gnu` الـ arch = `x86_64` فهيحمّل ELF لينكس ويسمّيه `vyse-usenet` (غلط) — اتصلّح: اختيار الـ asset بـ `target_os` + `arch` |
| `image_loader.rs` | كاش الصور تحت `XDG_CACHE_HOME` / `HOME` فقط |
| `nuvio-store` | بيدعم `%APPDATA%` و`XDG_DATA_HOME` بالفعل — **لا تغيير** |
| Usenet runtime | `nuvio-app/services/usenet.rs` كان بيبحث عن `vyse-usenet` بدون `.exe` على ويندوز — اتصلّح بـ `engine_name()` تحت `cfg(windows)` |
| `locate_libmpv()` | بيدعم `libmpv-2.dll` جنب exe و`NUVIO_LIBMPV` — **لا تغيير** |

---

## 1. تجهيز أدوات البناء (MSYS2 + Rust GNU)

الاختيار الأنسب محلياً: **MSYS2 (ucrt64) + target `x86_64-pc-windows-gnu`**، لأن `gtk4-sys` بيعتمد على pkg-config والـ DLLs بتاعة MSYS2. (في MSYS2 الحديث GTK4 موجود في `ucrt64`؛ `mingw64` مبقاش فيه GTK4.)

```powershell
# 1) ثبّت MSYS2 من https://www.msys2.org/ (C:\msys64) أو فكّ الأرشيف portable على D:\msys64
#    لازم NTFS: WinBtrfs (noacl) بيكسر pacman-key/GPG (جرّبناه على F: وفشل)
# 2) من UCRT64 shell (MSYS2 الحديث بيحط GTK4 في ucrt64، مش mingw64):
pacman -Syu
pacman -S mingw-w64-ucrt-x86_64-gcc mingw-w64-ucrt-x86_64-gtk4 `
         mingw-w64-ucrt-x86_64-pkgconf mingw-w64-ucrt-x86_64-mpv `
         mingw-w64-ucrt-x86_64-webp-pixbuf-loader

# 3) من PowerShell العادي:
rustup target add x86_64-pc-windows-gnu
```

التحقق قبل أي تعديل كود (غيّر `C:\msys64` لو portable على `D:\msys64`):

```powershell
$env:PATH = "D:\msys64\ucrt64\bin;$env:PATH"
$env:PKG_CONFIG_PATH = "D:\msys64\ucrt64\lib\pkgconfig"
pkg-config --modversion gtk4      # لازم يطلع 4.x
pkg-config --modversion mpv       # اختياري لو متاح
```

> السكربت بياخد `-MsysRoot D:\msys64` لو مش مثبت في المكان الافتراضي.

> بديلMSVC + gvsbuild ممكن بس إعدادته أصعب؛ لو استخدمته لازم كل الحزمة تبقى MSVC (مخلوطش GNU DLLs مع MSVC linker).

**بوابة المرحلة:** `cargo check --target x86_64-pc-windows-gnu` يوصل لمرحلة تجميع Rust ويقع بس بالأخطاء المتوقعة في §2–§4 (مش بخطأ "GTK-4.0 not found").

---

## 2. مشغل بلا نافذة على ويندوز (تم التنفيذ)

**الملفات:** `crates/nuvio-player/src/lib.rs`, `crates/nuvio-player/src/player.rs`, `crates/nuvio-player/src/visuals.rs`, `crates/nuvio-player/src/linux.rs`

1. في `lib.rs` غيّر قيد `render_gl` من `all(target_os = "linux", feature = "gtk4-render")` إلى `feature = "gtk4-render"` فقط، عشان الوحدة تبقى متاحة على النظامين (كودها أصلاً محايد: `libloading` + mpv render API).
2. في `player.rs` أضف تحت `#[cfg(feature = "gtk4-render")]`:
   - `Player::open_headless(api, session, request, sink)` — بلا `wid`، بلا container، بلا `win::create_container`، بلا D3D11 tuner. يعمل زي `linux.rs:1233`: يحط خيارات `vo=libmpv`، `mpv.initialize()`، `observe`، يبدأ thread الأحداث، يحط style الافتراضي، **وميحملش `request.url`** (لازم `MpvGlContext` يتعمل أولاً).
   - `Player::raw_mpv_handle()` → `self.mpv().raw_handle()`.
   - فكّل إعدادات الـ startup المشتركة في دالة مساعدة عشان ما نكررش كود `player.rs`/`linux.rs`؛ بدل ما نحط `wid` في وضع headless.
3. خلي `opt_env` الخاص بـ GPU/D3D11 (`unified_memory_gpu`, `shader_cache_dir`) يعمل بس في المسار العادي؛ في headless نستخدم خيارات mpv المحايدة.

**اللي اتنفّذ فعلياً:**
- `render_gl` بقى متاح بـ `feature = "gtk4-render"` على النظامين، و`Chapter` اتضافت لتصديرات ويندوز.
- `open_headless()` و`raw_mpv_handle()` اتضافوا في `player.rs` تحت الـ feature: `vo=libmpv`، بلا `wid`/container/D3D11، بلا تحميل تلقائي للـ URL، وevent loop مستقل (`headless_event_loop`) بلا Tuner ولا display-sync.
- أوامر `SetMotion/SetEnhancement/SetPicture/SetCompare` في الوضع headless بتستخدم `visuals.rs` بدل Tuner (عشان ما يفرضوش `vo=gpu-next`).
- `VisualsState/apply_visuals` اتنقلوا من `linux.rs` لـ `visuals.rs` مشترك — سلوك لينكس نفسه، بس الكود بقى قابل للاستخدام على ويندوز.

**بوابة المرحلة:** ✅ `cargo check -p nuvio-player --target x86_64-pc-windows-msvc` نجح بـ default features وبـ `--features gtk4-render` (بدون warnings)، واختبار API منفصل أكد إن `open_headless`, `raw_mpv_handle`, `Chapter` و`render_gl::MpvGlContext` متاحين لحزمة GTK4.

---

## 3. GL loader لويندوز (تم التنفيذ)

**الملف:** `apps/nuvio-gtk4/src/gl_loader.rs`

- سيب الدوال الحالية (`egl()`, `glx()`, `dlsym`) زي ما هي تحت `#[cfg(unix)]`.
- أضف فرع `#[cfg(windows)]` بنفس التوقيع `pub fn get_proc_address(name: &str) -> *mut c_void`:
  1. حمّل `opengl32.dll` بـ `libloading` (مكتبة ثابتة في `OnceLock`).
  2. دور على `wglGetProcAddress`؛ لو رجع مؤشر غير null استخدمه للـ extensions.
  3. للدوال الأساسية (`glGetString`, `glClear`, ...) استخدم `Library::get` مباشرة (GetProcAddress).
  4. الترتيب: `wglGetProcAddress` → `opengl32.dll` → null.
- `has()` يشتغل تلقائياً من `get_proc_address`.

> مفيش حاجة لـ crate إضافي: `libloading` موجود أصلاً، و`get` على ويندوز بيستخدم `GetProcAddress`.

**اللي اتنفّذ فعلياً:** كود EGL/GLX/dlsym اتنقل لـ `mod unix` زي ما هو، واتضاف `mod windows` بيحمّل `opengl32.dll` مرة واحدة في `OnceLock`، يجرّب `wglGetProcAddress` (ويرفض القيم 1/2/3 كـ sentinels)، ثم يرجع لدوال GL الأساسية المصدّرة من الـ DLL. `has()` شغالة من التوقيع الموحّد.

**بوابة المرحلة:** ✅ `gl_loader.rs` اتحلل منفرداً على target ويندوز **ولينكس** (`cargo check`) بنجاح. فحص RENDERER/VERSION وقت التشغيل لسه محتاج MSYS2/GTK4.

---

## 4. Usenet: اكتشاف ويندوز وتحميل ملف ويندوز (تم التنفيذ)

**الملفات:** `apps/nuvio-gtk4/build.rs`, `crates/nuvio-app/src/services/usenet.rs`

- الـ asset selector صار `(target_os, target_arch, file, sha256)` بدل `(arch, ...)`، وبيقرأ `CARGO_CFG_TARGET_OS` + `CARGO_CFG_TARGET_ARCH`.
- أُضيف asset لويندوز من `binaries/manifest.json` بتاع VyseTV:
  - `vyse-usenet-windows-amd64.zip`
  - sha256: `9821a4739a89db5742a2134933593295d483bc35363ef70f27429a86c2897936`
  - جوّه الـ zip ملف واحد: `vyse-usenet.exe` (11,449,856 bytes) — اتأكدنا منه بالتنزيل والمقارنة.
- اسم الملف الجاري شحنه بيتحدد من `target_os`: `vyse-usenet.exe` على ويندوز و`vyse-usenet` على لينكس (اللي لينكس ما اتحولش).
- الفك على ويندوز بـ PowerShell `Expand-Archive` (ما بيحتاجش تثبيت `unzip`)، وعلى لينكس لسه `unzip` زي ما كان.
- `engine_name()` في `nuvio-app` بيخلي البحث عن المحرّك (جنب exe، `lib/`, PATH، والنسخة المدمجة) يستخدم `.exe` على ويندوز.
- `NUVIO_USENET_SKIP_DOWNLOAD=1` و`NUVIO_USENET_ENGINE` لسه بيشتغلوا زي ما هما.

**بوابة المرحلة:** `cargo build --target x86_64-pc-windows-gnu` يحمّل `vyse-usenet-windows-amd64.zip` ويشحن `vyse-usenet.exe`، ومفيش ELF لينكس في `target/.../lib/`.

---

## 5. مسارات وقت التشغيل وتفاصيل صغيرة

**الملف:** `apps/nuvio-gtk4/src/gtk_ui/image_loader.rs` (تم)

- الكاش تحت `XDG_CACHE_HOME`/`HOME` فضل تحت `#[cfg(unix)]`.
- أُضيف `#[cfg(windows)]`: `%LOCALAPPDATA%\NuvioNextGen\gtk-images` (أو `APPDATA` كـ fallback).

**كمان اتصلّح أثناء المراجعة:** `gtk_ui/screens/livetv.rs` كان بيستخدم `localtime_r`/`tm_gmtoff` (glibc فقط) — اتضاف بديل `glib::DateTime::now_local().utc_offset()` تحت `#[cfg(windows)]`. `main.rs` و`app.rs` كانوا أصلاً محاطين بـ `#[cfg(target_os = "linux")]`.

**مراجعة سريعة (grep فقط، تعديل تحت cfg عند اللزوم):**

```powershell
# من جوه apps/nuvio-gtk4
rg "Command::new|/tmp|/usr/|libc::|dlsym|XDG_|HOME\"|symlink|chmod" src crates
```

- `nuvio-store` و`services/usenet.rs` اتأكد بالفعل إنهم بيدعموا ويندوز → ما تتغيرش.
- أي `std::env::var("HOME")` في كود مشترك ياخد fallback لـ `USERPROFILE` تحت `cfg(windows)`.

---

## 6. البناء والتشغيل محلياً

السكربت `apps/nuvio-gtk4/scripts/build-windows.ps1` بيعمل كل الخطوات (PATH/PKG_CONFIG_PATH، التحقق
من GTK4، بناء الـ target، نسخ `libmpv-2.dll`، وطباعة أمر التشغيل):

```powershell
# أول مرة (يضيف target لو ناقص) — استخدم -MsysRoot لو MSYS2 مش على C:
powershell -NoProfile -ExecutionPolicy Bypass -File apps\nuvio-gtk4\scripts\build-windows.ps1 -MsysRoot D:\msys64 -AddTarget

# بعدها
powershell -NoProfile -ExecutionPolicy Bypass -File apps\nuvio-gtk4\scripts\build-windows.ps1 -MsysRoot D:\msys64
powershell -NoProfile -ExecutionPolicy Bypass -File apps\nuvio-gtk4\scripts\build-windows.ps1 -MsysRoot D:\msys64 -Release
```

التشغيل (بيضبط `PATH` + `XDG_DATA_DIRS` + `GSETTINGS_SCHEMA_DIR` + gdk-pixbuf loaders):

```powershell
# تشغيل عادي
powershell -NoProfile -ExecutionPolicy Bypass -File apps\nuvio-gtk4\scripts\run-windows.ps1 -MsysRoot D:\msys64

# اختبار تلقائي: يحمّل الفيديو، يتأكد إن التشغيل تقدّم، ويخرج 0/1
powershell -NoProfile -ExecutionPolicy Bypass -File apps\nuvio-gtk4\scripts\run-windows.ps1 -MsysRoot D:\msys64 `
    -TestFile C:\path\clip.mp4 -SelfTest -Diag
```

أو يدويًا:

```powershell
cd apps\nuvio-gtk4
$env:PATH = "D:\msys64\ucrt64\bin;$env:PATH"
$env:PKG_CONFIG_PATH = "D:\msys64\ucrt64\lib\pkgconfig"
# لا تضبط NUVIO_USENET_SKIP_DOWNLOAD هنا: بناء ويندوز هيحمّل vyse-usenet-windows-amd64.zip

cargo build --target x86_64-pc-windows-gnu
```

- الحزمة `[workspace]` مستقلة، فالناتج في `apps\nuvio-gtk4\target\x86_64-pc-windows-gnu\debug\nuvio-gtk4.exe`
  (مش `target` بتاع الـ workspace الأم).
- `libmpv-2.dll` لازم جنب الـ exe (السكربت بينسخه، أو استخدم `NUVIO_LIBMPV`).
- شغّل من UCRT64 shell (عشان PATH فيه DLLs بتاعة GTK4) أو خلي `D:\msys64\ucrt64\bin` في PATH:

```powershell
$env:NUVIO_GTK_TEST_FILE = "C:\path\clip.mp4"
$env:NUVIO_GTK_DIAG = "1"
.\apps\nuvio-gtk4\target\x86_64-pc-windows-gnu\debug\nuvio-gtk4.exe
```

**قائمة التحقق:**
- [x] النافذة بتفتح والشريط الجانبي/الرئيسية بيظهروا
- [x] `GLArea` بيرسم، mpv render context اتعمل (Diagnostics)
- [x] فيديو + صوت + hardware decode (`d3d11va-copy`) + إطار مقروء (`gl_error=0x0`)
- [ ] تحميل الصور والـ catalogs (شبكة) — يحتاج حساب/إضافة
- [ ] 5 دورات فتح/إغلاق من غير crash
- [x] الاعتماديات مفيهاش `gtk-3` ولا `webkit2gtk` (`objdump -p`: 41 DLL، أهمها `libgtk-4-1.dll`)

### نتيجة البناء والتشغيل الفعلية (2026-12-07)

- البيئة: MSYS2 على `D:\msys64`، `ucrt64`، GTK 4.24.2، gcc 16.2.0، Rust `x86_64-pc-windows-gnu`.
- `cargo build` نجح، والناتج: `apps/nuvio-gtk4/target/x86_64-pc-windows-gnu/debug/nuvio-gtk4.exe`
  مع `libmpv-2.dll` جنبه و`lib/vyse-usenet.exe` (11,449,856 bytes) مشحون.
- الـ selftest (فيديو اختبار 5 ثواني عبر ffmpeg) أعطى:
  `GL renderer: Intel(R) Iris(R) Xe Graphics | 4.6.0`، `mpv render context ready`،
  `hwdec=d3d11va-copy`، `fps=24.00`، `t=5.00/5.00`، `=> PASS`.
- إصلاحان اكتُشفا وقت التشغيل:
  1. `nuvio-player/src/mpv.rs`: `setlocale(LC_NUMERIC, "C")` كان على `cfg(not(windows))` فقط؛
     أُضيف فرع ويندوز (UCRT: `LC_NUMERIC = 4`) لأن libmpv يرفض `mpv_create` بدونها.
  2. `apps/nuvio-gtk4/src/app.rs`: `file://F:\...` غير صالح على ويندوز؛ صار mpv يستقبل المسار
     المحلي مباشرة تحت `cfg!(windows)` (لينكس كما هو).
- تحقق لينكس: `cargo check -p nuvio-player --target x86_64-unknown-linux-gnu --no-default-features --features gtk4-render`
  نجح (بـ `x11.pc` وهمي لعبور build script الخاص بـ `x11` في بيئة cross) — أي أن كود لينكس المشترك سليم.

### تكبير الواجهة وإصلاح شاشة المصادر

- **المقياس الافتراضي: ويندوز 1.5×، لينكس 1.0.** GTK بيحترم Windows DPI فوقه
  (2560×1600 عند 175%)، فالنتيجة أكبر؛ لو كبير أوي `-Scale 1.25`/`NUVIO_GTK_SCALE`.
- **الأداء:** release build ضروري (debug أبطأ بكتير)؛ صور الكروت lazy عند أول رسم + كاش
  textures في الذاكرة (192MB) + صورة الهيرو عند ظهور شريحتها + تقليل كروت الصفوف +
  **فك/تصغير الصور على خيوط خلفية** (مش GTK thread) لسلاسة الاسكرول.
- **لوجوهات الخدمات/الشبكات:** لو المجلد عنده `titleLogoUrl` بس، بيتعرض اللوجو بـ
  `contain` (وسط بطاقة داكنة) بدل الحرف الأول. لوجوهات Prime/Hulu/Netflix صيغتها **WebP**؛
  لازم حزمة `mingw-w64-ucrt-x86_64-webp-pixbuf-loader` وإلا gdk-pixbuf يفشل في فكها.
- **سلاسة الاسكرول:** فك/تصغير صور الكروت (حد 1024px) على **خيوط خلفية** ثم إنشاء
  `MemoryTexture` على GTK thread فقط؛ مع كاش 192MB. release selftest: 0 dropped frames.
- التكبير بيغطي الـ CSS كله (`gtk_ui/mod.rs::scale_css`: كل قيم `px`) **وكمان** الأحجام المكتوبة
  في الكود (`gtk_ui::px`): البوسترات، الشريط الجانبي، الأفاتارات، الإعدادات، Live TV، المشغل…
- إصلاح شاشة المصادر: `.stream-row` بقى `background-image: none` + `color` صريح، وعلى ويندوز
  بنفرض `gtk-application-prefer-dark-theme` (لينكس بيفضل على سلوك الثيم الحالي).
- تحقق بصري: لقطة شاشة بعد التكبير (شاشة «من يشاهد؟» والبروفايلات) — العناصر كلها أكبر،
  والـ selftest PASS بعد التغيير بدون أي تحذيرات CSS.
- **مراجعة شاشة الهوم كاملة (بعد ملاحظة أن «متابعة المشاهدة» فقط كانت بتكبر):**
  - السبب: كروت Discover/Streaming/Networks هي **Collections/Folders** و`home.rs::folder_card`
    كانت بتستخدم مقاسات ثابتة (270/170/255) بدون `px()`.
  - تم تكبير `folder_card` لكل الأشكال، بالإضافة إلى `meta_card` و`continue_card` و`see_all_card`،
    ومسافات/هوامش صفوف الهوم (`section_with_action`/`catalog_row`) وسپينر التحميل.
  - الهيرو مقاسه ثابت (500px) عن قصد عشان ميزدادش ويغطي الصفوف.
- **اكتشاف مهم:** «مفيش أي اختلاف» كان سببه أن نسخة قديمة من `nuvio-gtk4` كانت شغالة،
  وGTK يمنع تشغيل نسخة ثانية (single instance) فالتشغيل الجديد كان يرجع للقديمة.
  الحل: قتل النسخة القديمة، وتغيير عنوان النافذة إلى **`Nuvio Astra · GTK4`** للتمييز،
  و`-Diag` يطبع `ui scale=...`.
- **شاشة المصادر:** كانت نافذة ثابتة 1000×780 (صغيرة عند 2×). بقت تتوسع مع المقياس وحجم
  النافذة الأب (حتى ~92% عرضًا و88% ارتفاعًا) وقابلة للتحجيم.
- **زر الرجوع في RTL:** بقى مثبتًا على اليمين ويشير `→` (كان يعتمد على لغة النص المترجم،
  فلما تكون الواجهة عربية والتسمية إنجليزية كان يقع على اليسار).
- للتأكد من المقياس الفعلي في أي تشغيل: `-Diag` يطبع `[gtk4][diag] ui scale=1.50` (المتوقع على ويندوز)،
  وأي قيمة مختلفة تعني override من `NUVIO_GTK_SCALE`/`-Scale`.

---

## 7. بوابة الرجوع للينكس (إلزامية قبل الدمج)

بعد كل تعديل، على Linux:

```bash
cd apps/nuvio-gtk4
cargo build --release
ldd target/release/nuvio-gtk4 | grep -E 'gtk-3|webkit2gtk' && echo FAIL || echo OK
NUVIO_GTK_TEST_FILE=/path/clip.mp4 NUVIO_GTK_SELFTEST=1 cargo run --release
```

- قارن النتيجة بـ `PHASE1_RESULTS.md` / `PHASE2_RESULTS.md` — مفيش regression.
- راجع الـ diff وتأكد إن كل سطر جديد إما `#[cfg(windows)]` أو مضاف في مسار مشترك ما بيغيّرش سلوك يونكس.

---

## 8. مخاطر معروفة

| الخطر | التعامل |
|---|---|
| خلط ABI (MSVC rust + GTK.dll من MSYS2) | نستخدم GNU target طول الخط، أو gvsbuild طول الخط |
| `x86_64-pc-windows-gnu` (Rust) مع مكتبات `ucrt64` (UCRT) | لو ظهر خطأ link/CRT نجرّب `x86_64-pc-windows-gnullvm` مع بيئة `clang64` |
| D3D11/Win32 tuner يشتغل في headless ويعمل crash | نفصل مسار `open_headless` عن `start()` تماماً |
| `libmpv-2.dll` من غير mpv render API | نتأكد إن الـ DLL مبني بـ `mpv_render_context_create` (النسخة الرسمية 0.3x مدعومة) |
| GLArea على ويندوز بيطلب GL أعلى من اللي mpv بيدعمه | نضبط `set_required_version` في حدود متوافقة ونفحص بـ `NUVIO_GTK_DIAG=1` |
| اختلاف الخطوط/RTL على ويندوز | فحص بصري لشاشة الإعدادات + العربية |
| `process_rss_mb`/`process_fd_count` بيقروا `/proc` ويرجعوا 0 على ويندوز | مقبول للبناء المحلي؛ التشخيص بس. لو احتاجنا قياسات RSS لاحقاً نستخدم `GetProcessMemoryInfo`. |

---

## 9. ملفات متوقع تعديلها (الحد الأدنى)

1. `crates/nuvio-player/src/lib.rs` — توسيع قيد `render_gl` + تصدير `Chapter` (تم).
2. `crates/nuvio-player/src/player.rs` — `open_headless` + `raw_mpv_handle` + event loop مستقل (تم).
2b. `crates/nuvio-player/src/visuals.rs` — استخراج حالة الصور المشتركة (تم).
2c. `crates/nuvio-player/src/linux.rs` — استيراد `visuals.rs` بدل التعريف المحلي (تم؛ السلوك زي ما هو).
3. `apps/nuvio-gtk4/src/gl_loader.rs` — فرع WGL (تم).
4. `apps/nuvio-gtk4/build.rs` — اكتشاف `target_os` وتحميل `vyse-usenet-windows-amd64.zip` + شحن `vyse-usenet.exe` (تم).
5. `crates/nuvio-app/src/services/usenet.rs` — `engine_name()` للبحث عن `.exe` على ويندوز (تم).
6. `apps/nuvio-gtk4/src/gtk_ui/image_loader.rs` — كاش ويندوز (تم).
6b. `apps/nuvio-gtk4/src/gtk_ui/screens/livetv.rs` — offset التوقيت على ويندوز عبر GLib (تم).
6c. `crates/nuvio-player/src/mpv.rs` — `setlocale(LC_NUMERIC, "C")` لويندوز (تم؛ فرع لينكس كما هو).
6d. `apps/nuvio-gtk4/src/app.rs` — مسار الملف المحلي لـ mpv على ويندوز بدل `file://F:` (تم).
7. `apps/nuvio-gtk4/README.md` — إضافة قسم "البناء على ويندوز" (بدون تغيير أوامر لينكس) (تم).
8. `gtk4-migration/README.md` — رابط لهذه الخطة (تم).
9. `apps/nuvio-gtk4/scripts/build-windows.ps1` — سكربت بناء ويندوز (تم).
10. `apps/nuvio-gtk4/scripts/run-windows.ps1` — سكربت تشغيل + selftest + `-Scale` (تم).
11. `apps/nuvio-gtk4/src/gtk_ui/mod.rs` — تكبير CSS + `gtk_ui::px` + dark theme على ويندوز (تم).
12. `apps/nuvio-gtk4/src/gtk_ui/style.css` — `.stream-row` تباين (تم).
13. ملفات GTK4 اللي فيها أحجام كود (components/sidebar/avatar/screens/player) — `px(...)` (تم).

**ما يتغيرش:** `Cargo.toml` الأساسي، `apps/nuvio-desktop`، `crates/nuvio-store`، أي كود لينكس حالي (الـ `cfg(unix)` في `usenet.rs` زي ما هو).
