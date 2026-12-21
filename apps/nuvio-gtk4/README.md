# nuvio-gtk4

برنامج **Nuvio GTK4** — عميل Nuvio الأصلي لواجهة GTK4 على Linux وماك.

## الحالة

- [x] حزمة مستقلة عن workspace الأم.
- [x] مشغل `GLArea` + `mpv_render_context` (`render_gl.rs`).
- [x] `Player::open_headless` + `raw_mpv_handle` في `nuvio-player`.
- [x] `PlayerSession` (أوامر mpv على خيط عامل) + شريط تحكم أولي.
- [x] `AppCore` مشترك من `crates/nuvio-app`.
- [x] شاشات Sidebar/Home/Profiles (المرحلة 2).
- [x] شاشات Details/Streams/TMDB/Search (المرحلة 3).
- [x] Live TV/M3U/Settings/Packaging (المرحلة 4).
- [x] اختبار بناء وتشغيل على Linux (Wayland + X11) — إعادة تحقق 15 ديسمبر 2026: `cargo build --release` ناجح، و`NUVIO_GTK_SELFTEST=1` PASS على Wayland وX11 (انظر `IMPLEMENTATION_STATUS.md`).

## المبادئ

- لا اعتماد على `tauri` أو `webkit2gtk` أو `gtk = 0.18`.
- `nuvio-player` يُستورد بـ `default-features = false, features = ["gtk4-render"]`.
- OpenGL عبر `glow` + `gl_loader.rs` (EGL → GLX → dlsym)، بلا `libepoxy`.
- المشغل يعمل على Wayland و X11 دون `wid` أو `XShape`.

## قوائم المشغل

- زر الترجمة (أو `S`): تبويبا «الترجمات» و«الضبط». تبحث الإضافات عن ترجمات الفيديو عند فتح
  القائمة، وتُجمّع النتائج مع ترجمات الملف حسب اللغة واللغات المفضّلة في البروفايل. من تبويب
  «الضبط» يمكن تغيير التأخير، والمزامنة بالصوت، والحجم/الارتفاع/العريض/الحدود (يُحفظ في البروفايل).
- زر تحسين الصورة: «الجودة» (إيقاف/أفلام وأنمي)، «التأثيرات» (حدة/تعقيق/تحسين/ضوضاء/تدرجات)،
  «اللون» (إعدادات مسبقة + خمسة مؤشرات)، و«السلاسة» (أصلي/ثابت/سلس + معدل الإطارات والمقارنة).
- بقية الأزرار: الصوت، السرعة، الفصول، المصادر، وضع الصورة، الحلقة التالية، تخطي المقدمة، PiP،
  الإحصائيات، ملء الشاشة.

## البناء (Linux)

```bash
cd apps/nuvio-gtk4
cargo build --release
```

## البناء والتشغيل (Windows x64)

مرة واحدة من MSYS2 UCRT64 shell (على MSYS2 الأقدم استخدم `mingw64` بدل `ucrt64`):

```bash
pacman -Syu
pacman -S mingw-w64-ucrt-x86_64-gcc mingw-w64-ucrt-x86_64-gtk4 `
         mingw-w64-ucrt-x86_64-pkgconf mingw-w64-ucrt-x86_64-mpv `
         mingw-w64-ucrt-x86_64-webp-pixbuf-loader
rustup target add x86_64-pc-windows-gnu
```

> حزمة `mpv` بتشيل `libmpv-2.dll` (مفيش حزمة منفصلة اسمها `libmpv`).
> `webp-pixbuf-loader` ضرورية لصور WebP (لوجوهات Prime Video/Hulu/Netflix وغيرها).

ثم من PowerShell (السكربت بيضبط `PATH` و`PKG_CONFIG_PATH` للعملية الحالية بس):

```powershell
# MSYS2 على D:\msys64 (لو على C:\msys64 شيل -MsysRoot)
powershell -NoProfile -ExecutionPolicy Bypass -File apps\nuvio-gtk4\scripts\build-windows.ps1 -MsysRoot D:\msys64 -AddTarget
```

السكربت بينسخ `libmpv-2.dll` جنب الـ exe. التشغيل والاختبار:

```powershell
# تشغيل عادي (بيضبط PATH وXDG_DATA_DIRS وGSETTINGS_SCHEMA_DIR وgdk-pixbuf loaders)
powershell -NoProfile -ExecutionPolicy Bypass -File apps\nuvio-gtk4\scripts\run-windows.ps1 -MsysRoot D:\msys64

# اختبار تلقائي لفيديو: يخرج 0 لو التشغيل تقدّم فعلاً
powershell -NoProfile -ExecutionPolicy Bypass -File apps\nuvio-gtk4\scripts\run-windows.ps1 -MsysRoot D:\msys64 `
    -TestFile C:\path\clip.mp4 -SelfTest -Diag
```

**التكبير:** ويندوز افتراضيًا **1.5×** (ولينكس 1.0). GTK بيحترم Windows DPI فوق ده (شاشتك 2560×1600
عند 175%، فالناتج الفعلي أكبر). لو حسّيته كبير أوي: `-Scale 1.25`؛ ولو عايز أكبر: `2.0`
(أو `NUVIO_GTK_SCALE=...`). التكبير بيشمل كل كروت الهوم: متابعة المشاهدة، كتالوجات الإضافات،
**ومجلدات/مجموعات Discover وStreaming Services وNetworks**. مجلدات الخدمات/الشبكات اللي عندها
`titleLogoUrl` بس بقت تعرض اللوجو بدل الحرف.

**الأداء:** استخدم نسخة **release** دايماً (`-Release` ثم `-Profile release`). فك/تصغير صور الكروت
بقى على **خيوط خلفية** (مش GTK thread) عشان الاسكرول مايتقطعش، والصور بتتحمّل عند ظهورها فقط،
مع كاش في الذاكرة، وصور الهيرو شريحة بشريحة. نسخة debug أبطأ بكتير.

> قبل التشغيل اقفل أي نسخة قديمة: `Get-Process nuvio-gtk4 -ErrorAction SilentlyContinue | Stop-Process -Force`
> (GTK بيمنع أكثر من نسخة، فنسخة قديمة شغالة بتخلي التشغيل الجديد يفتح القديمة). عنوان النسخة الجديدة:
> **`Nuvio GTK4`**.

> **للأداء:** استخدم نسخة **release** (`build-windows.ps1 -Release` ثم `run-windows.ps1 -Profile release`).
> نسخة debug أبطأ بكتير في تحميل الصور والرسم. كمان صور الكروت بتتحمّل **عند ظهورها** فقط،
> وفي كاش للصور في الذاكرة، وصور الهيرو بتتحمّل شريحة بشريحة.

أوامر لينكس فوق ما اتغيرتش.

## البناء والتشغيل (macOS)

دعم ماك مستقل تمامًا عن كود لينكس وويندوز: مشغل libmpv خاص بماك
(`crates/nuvio-player/src/macos.rs`: Quartz OpenGL + CoreAudio/AVFoundation + VideoToolbox)،
تحميل OpenGL من `OpenGL.framework`، مسارات libmpv في `Frameworks`/`Resources` أو Homebrew،
ومسارات بيانات ماك (`~/Library/Application Support/NuvioNextGen` و`~/Library/Caches/NuvioNextGen`).

المتطلبات (Homebrew + Rust stable + Xcode command line tools):

```bash
brew install gtk4 mpv librsvg pkgconf
```

بناء حزمة `.app` و`.dmg` (يعمل على macOS فقط):

```bash
bash apps/nuvio-gtk4/scripts/build-macos.sh
# الناتج: dist/macos/NuvioGTK4.app و dist/macos/NuvioGTK4-<version>-<arch>.dmg
```

السكربت يبني نسخة release، ينزّل محرّك Usenet الرسمي لماك من `build.rs`، ينسخ
`libmpv.2.dylib` واعتماديات GTK4 في `Contents/Frameworks` مع إعادة كتابة مسارات التحميل،
ويجمع schemas وicons وgdk-pixbuf loaders في `Contents/Resources`، ثم يوقّع الحزمة
(ad-hoc افتراضيًا عبر `NUVIO_MACOS_SIGNING_IDENTITY`، وnotarization اختياري عبر
`NUVIO_MACOS_NOTARY_PROFILE`). محرّك P2P `libnuvio_engine.dylib` العالمي يُجلب من
NuvioDesktop إن لم يكن موجودًا عبر `NUVIO_ENGINE_DYLIB`.

للتشغيل أثناء التطوير بدون حزمة:

```bash
cd apps/nuvio-gtk4 && cargo run --release
```

> git workflow `.github/workflows/gtk4-macos.yml` يبني حزمة arm64 (Apple Silicon) على `macos-15`.

### التشغيل الأول على macOS (التوقيع وGatekeeper)
حزمة الماك موقّعة توقيعًا عشوائيًا (ad-hoc) وليست موقّعة بشهادة Apple Developer ID ولا موثّقة (notarized)، لذلك قد يعرض macOS رسالة «Nuvio GTK4 تالفة ولا يمكن فتحها» أو أنه لا يستطيع التحقق من التطبيق عند أول تشغيل. الحل:

1. انسخ `NuvioGTK4.app` إلى `/Applications`.
2. انقر بزر الماوس الأيمن على `NuvioGTK4.app` → «فتح» → «فتح» مرة أخرى.
3. أو شغّل:
```bash
xattr -r -d com.apple.quarantine /Applications/NuvioGTK4.app
```
4. أو من **إعدادات النظام → الخصوصية والأمان** اضغط **فتح على أي حال**.

### نسخة Intel (x86_64)
Homebrew لم يعد يوفّر حزم Intel لماك، لذا يستخدم سكربت البناء مسارات MacPorts (`/opt/local`) تلقائيًا. من GitHub Actions: شغّل workflow `gtk4-macos` يدويًا (`workflow_dispatch`) مع تفعيل خيار `build_intel`، وسيبني job `build-intel` على `macos-15-intel` بعد تثبيت `gtk4 +quartz` و`mpv` و`librsvg` من MacPorts (ممكن ياخد وقت طويل لأن بعض الحزم تُبنى من المصدر). محليًا على Intel Mac:

```bash
sudo port -N install gtk4 +quartz mpv librsvg pkgconfig
export PATH="/opt/local/bin:/opt/local/sbin:$PATH"
export PKG_CONFIG_PATH=/opt/local/lib/pkgconfig
bash apps/nuvio-gtk4/scripts/build-macos.sh
```

محرّك اليوزونت (`nuvio-usenet` من `NuvioMedia/nuvio-usenet-engine`، نفس الإصدار اللي
NuvioDesktop بتستخدمه) يُجمَع مع البناء: `build.rs` ينزّل الملف الجاهز للمنصّة (لينكس x64،
ويندوز x64، ماك arm64/x64) ويتحقق من SHA-256 ويضعه في `lib/nuvio-usenet` (أو
`lib/nuvio-usenet.exe` على ويندوز). لا يوجد كود Go داخل المشروع، والمحرّك يظل عملية خارجية.
لتحديثه أو تشغيله يدويًا:

```bash
bash scripts/bundle_usenet_engine.sh                  # يكشف النظام تلقائيًا
bash scripts/bundle_usenet_engine.sh macos-arm64      # أو linux-x64 / macos-x64 / windows-x64
```

للتخطي أو تحديد مسارك الخاص:

```bash
NUVIO_USENET_SKIP_DOWNLOAD=1 cargo build --release
NUVIO_USENET_ENGINE=/path/to/nuvio-usenet cargo run --release
```

عند التشغيل يبحث التطبيق عن المحرّك بجوار التنفيذي ثم في `lib/`؛ وإن كانت النسخة للقراءة فقط
(مثل AppImage) ينسخها إلى مجلد بيانات التطبيق ويمنحها صلاحية التنفيذ. لا يوجد تحميل وقت التفعيل.

## التحقق

```bash
ldd target/release/nuvio-gtk4 | grep -E 'gtk-3|webkit2gtk' && echo "FAIL" || echo "OK"
```

## الاختبار

```bash
NUVIO_GTK_TEST_FILE=/path/clip.mp4 cargo run --release
```

راجع `../../gtk4-migration/` للخطة الكاملة والمراحل 2–4.
