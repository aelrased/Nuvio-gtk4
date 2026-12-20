# NuvioAstragtk4 — مشروع GTK4 الجديد

هذا المجلد هو **المشروع الجديد** لـ Nuvio Astra بواجهة **GTK4 أصلية** ومشغل **libmpv** عبر `mpv_render_context`. المشروع القديم في `D:\opencode\NuvioAstra` يبقى مرجعاً فقط ولا يُعدّل.

## المصدر

- أُخذت شجرة العمل من `D:\opencode\NuvioAstra` مع استبعاد:
  - `target/` (17+ GB)
  - `dist/`
  - `.git/`
  - `node_modules/`
  - `nuvio-desktop-release`
  - `selftest.log`
  - `local.properties` (ملف محلي خاص بالجهاز)
- لا يوجد `.git` في هذه النسخة بعد. إذا أردت سجلاً جديداً:
  ```bash
  cd /mnt/d/opencode/NuvioAstragtk4
  git init
  git add .
  git commit -m "chore: fork NuvioAstra for native GTK4"
  ```

## الوثائق

| الملف | المحتوى |
|---|---|
| [`phase1_gtk4_migration.md`](phase1_gtk4_migration.md) | المرحلة 1: البنية، OpenGL Render Context، المشغل الكامل، مزامنة الصوت، Anime4K، الاختبارات |
| [`phase2_gtk4_migration.md`](phase2_gtk4_migration.md) | المرحلة 2: النواة المشتركة، Sidebar، WhoIsWatching، Home، تحميل الصور |
| [`phase3_gtk4_migration.md`](phase3_gtk4_migration.md) | المرحلة 3: Details، المصادر/Debrid/P2P، TMDB Entity، Search/Library |
| [`phase4_gtk4_migration.md`](phase4_gtk4_migration.md) | المرحلة 4: Live TV/M3U/EPG، الإعدادات، التغليف |
| [`remaining_plan.md`](remaining_plan.md) | **الخطة المتبقية المجمّعة**: M1–M6، المهام، المخاطر، بوابة القبول |
| `reference/` | نسخ المستندات الأصلية (مرجع فقط؛ لا تُنفّذ حرفياً) |
| [`PHASE1_RESULTS.md`](PHASE1_RESULTS.md) | نتائج Linux: البناء، Wayland/X11، Anime4K، دورة الحياة |
| [`PHASE2_RESULTS.md`](PHASE2_RESULTS.md) | نتائج الحساب/البروفايلات/الشريط/الرئيسية |
| [`DESIGN_PORT.md`](DESIGN_PORT.md) | نقل الهوية البصرية (ألوان/أشكال) من واجهة الويب إلى GTK4 |
| [`IMPLEMENTATION_STATUS.md`](IMPLEMENTATION_STATUS.md) | حالة المراحل 3–5 وما تبقّى |
| [`PLAYER_PARITY.md`](PLAYER_PARITY.md) | مقارنة المشغل GTK4 مع مشغل الويب والفروقات المُصلحة |
| [`SERVICES_SETTINGS.md`](SERVICES_SETTINGS.md) | إعدادات الخدمات: Trakt/Simkl/MDBList device flow + Discord + Debrid |
| [`COLLECTIONS_EDITOR.md`](COLLECTIONS_EDITOR.md) | محرر المجموعات: إضافة/تعديل/حذف مجموعة ومجلد ومصادر |
| [`DETAILS_WATCHED.md`](DETAILS_WATCHED.md) | علامة المشاهدة وأقسام التفاصيل القابلة للضبط |
| [`REMAINING_CLOSEOUT.md`](REMAINING_CLOSEOUT.md) | إزالة السجل + عرض الكل/ترقيم + إدارة البروفايلات + الرقابة الأبوية |
| [`DEEP_LINKS_I18N.md`](DEEP_LINKS_I18N.md) | nuvio:// + i18n + تفاصيل البروفايل/الكتالوج |
| [`IPTV_SETUP.md`](IPTV_SETUP.md) | بوابة Xtream المضافة للبث المباشر |
| [`USENET_REFERENCE.md`](USENET_REFERENCE.md) | مرجع VyseTV لدعم Usenet (NZB/NNTP/Newznab) — خطة النقل |
| [`WINDOWS_LOCAL_BUILD_PLAN.md`](WINDOWS_LOCAL_BUILD_PLAN.md) | خطة بناء وتشغيل `nuvio-gtk4` محلياً على ويندوز بدون تأثير على لينكس |
| [`PLUGINS_REVIEW_VYSETV.md`](PLUGINS_REVIEW_VYSETV.md) | مراجعة plugins في VyseTV ومقارنتها بنقل Nuvio + فجوات قابلة للإصلاح |
| [`FULL_COMPARISON.md`](FULL_COMPARISON.md) | مقارنة شاملة للتطبيق كله مع الفرع الرئيسي |

## حالة التنفيذ

- ✅ نُقلت `services/` و`streams.rs` و`audio_sync.rs` إلى `crates/nuvio-app`.
- ✅ أُضيف `AppCore` (بلا Tauri/GTK) وأُعيد تصديره في Tauri.
- ✅ `cargo check -p nuvio-app` و`cargo check -p nuvio-desktop` ينجحان.
- ✅ أُضيف `render_gl.rs` و`Mpv::raw_handle` و`Player::open_headless`.
- ✅ أُنشئت حزمة `apps/nuvio-gtk4` (مستقلة) مع المشغل والشاشة الأولى.
- ✅ المرحلة 1 على Linux: بناء debug/release، فيديو Wayland وX11، Anime4K، مزامنة بالصوت، 10 دورات بلا تسريب (انظر `PHASE1_RESULTS.md`).
- ✅ المرحلة 2: `account`/PIN في `nuvio-app`، تحميل صور، شريط جانبي، بوابة بروفايلات، رئيسية حقيقية (انظر `PHASE2_RESULTS.md`).
- ✅ **نسخة ويندوز (بناء محلي):** بناء وتشغيل ناجح بـ GTK 4.24.2 (MSYS2 `ucrt64`) وRust GNU، والـ selftest PASS مع `d3d11va` و`GLArea` (Intel Iris Xe / OpenGL 4.6). التفاصيل في [`WINDOWS_LOCAL_BUILD_PLAN.md`](WINDOWS_LOCAL_BUILD_PLAN.md).
- ⏳ شاشات المرحلة 3 (التفاصيل/المصادر/البحث/المكتبة) والمرحلة 4.
- 🔄 روجعت الواجهة مقابل الفرع الرئيسي (29 نوفمبر 2026): حُذف تبويب «استكشف» (صار داخل البحث)، وترتيب التبويبات الرئيسية/البث/البحث/المكتبة، والإعدادات أسفل الشريط. التفاصيل في `remaining_plan.md` §0.
- ⏳ التغليف وCI.

## الهيكل

```
NuvioAstragtk4/
├── apps/
│   ├── nuvio-desktop/      # Tauri (مرجع للمقارنة حتى اكتمال نقل النواة)
│   └── nuvio-gtk4/         # ★ البرنامج الجديد (Linux)
├── crates/
│   ├── nuvio-app/          # ★ نواة مشتركة بلا Tauri/GTK (تُنشأ في المرحلة 1)
│   └── nuvio-player/       # المشغل + render_gl
└── gtk4-migration/         # ★ هذه الوثائق
```

## قواعد العمل

1. كل التعديلات في `D:\opencode\NuvioAstragtk4` فقط.
2. لا تُضف `gtk4` إلى `apps/nuvio-desktop` (Tauri)؛ GTK3 وGTK4 لا يجتمعان في عملية واحدة.
3. لا تحذف وحدة من `apps/nuvio-desktop/src` قبل وجود مقابل عامل في `crates/nuvio-app` مع اختبار.
4. بعد بناء `nuvio-gtk4` تحقق:
   ```bash
   ldd target/release/nuvio-gtk4 | grep -E 'gtk-3|webkit2gtk' && echo "FAIL" || echo "OK"
   ```
5. متطلبات Linux:
   ```bash
   sudo apt install build-essential pkg-config libgtk-4-dev libepoxy-dev libmpv-dev libwayland-dev libx11-dev
   ```

## البدء

```bash
cd /mnt/d/opencode/NuvioAstragtk4
cat gtk4-migration/phase1_gtk4_migration.md
```

نفّذ مهام المرحلة 1 بالترتيب، ثم أنشئ `gtk4-migration/PHASE1_RESULTS.md` بنتائج:
- `cargo build --release`
- `ldd` (غياب GTK3/WebKit)
- تشغيل Wayland
- تشغيل X11/XWayland
- فتح/إغلاق 5 مرات
- Anime4K
- مزامنة الصوت
