# نتائج المرحلة 1 — Linux (GTK4 + libmpv)

**التاريخ:** 29 نوفمبر 2026
**البيئة:** Linux، GTK 4.24، libmpv 2.5 (mpv 0.41)، Mesa Intel Iris Xe، جلسة GNOME/Wayland مع XWayland.

## 1. البناء

| الأمر | النتيجة |
|---|---|
| `cargo build` في `apps/nuvio-gtk4` | ✅ |
| `cargo build --release` | ✅ (‏8.5 MB بعد strip) |
| `ldd target/release/nuvio-gtk4 \| grep -E 'gtk-3\|webkit2gtk'` | ✅ فارغ |
| `cargo test -p nuvio-player --no-default-features` | ✅ ‏3/3 (شيدرات Anime4K) |
| `cargo check -p nuvio-player --target x86_64-pc-windows-gnu` | ✅ (لم ينكسر مسار Windows) |

إصلاحات مطلوبة لأول بناء:

- `PlayerCommand::SetBuffer` في `linux.rs` كان ينقصه `back_bytes`، وأُضيف `demuxer-max-back-bytes`.
- `SetSubtitleSpeed` و`FrameStep` ناقصان في `linux.rs`، أُضيفا.
- `SnapshotSink` يُستورد من جذر الحزمة لا من `mpv`.
- `GLArea::make_current()` يعيد `()` في GTK4 0.11: الفحص عبر `GLArea::error()`.
- `Application::run/connect_activate` تحتاج `gtk4::prelude::*` في `main.rs`.

## 2. الرسم

| الاختبار | النتيجة |
|---|---|
| Wayland: تشغيل فيديو 1280×720 h264 | ✅ ‏`hwdec=nvdec-copy`، ‏`fps=30`، ‏`dropped=0` |
| قراءة الإطار من FBO (فحص تشخيصي) | ✅ ‏`mean_luma=45.3` و`gl_error=0` |
| X11/XWayland: لقطة شاشة | ✅ الفيديو يظهر (TOP أعلى وBOTTOM أسفل، غير مقلوب) |
| تغيير الحجم (600×800 و900×500) | ✅ يحافظ على النسبة مع أشرطة سوداء |
| `mpv_render_context_free` قبل `mpv_terminate_destroy` | ✅ الترتيب في `close_player` (سياق GL ثم نواة mpv) |

> لقطة Wayland غير ممكنة على هذه الجلسة (GNOME يمنع `org.gnome.Shell.Screenshot` بلا بوابة)، لذلك التحقق على Wayland تم بقراءة FBO من داخل التطبيق نفسه.

## 3. المشغل

- شريط التقديم بالسحب: لا يحدث ارتداد أثناء السحب (`seeking` flag).
- سرعة التشغيل: قائمة 0.5×–2.0× (أُضيفت في هذه المرحلة).
- تأخير الترجمة/الصوت: صفوف ±100 ms داخل قائمتي الترجمة والصوت.
- قوائم الصوت والترجمة تُبنى من `PlayerSnapshot.tracks`.
- ملء الشاشة + `F`، و`Esc` يخرج من ملء الشاشة ثم يغلق المشغل.
- إخفاء الشريط والمؤشر بعد 3 ثوانٍ.
- Spinner أثناء التخزين المؤقت، ولوحة خطأ عند فشل الرابط (`loading failed …`).
- زر «مزامنة الترجمة بالصوت» يعمل: خيط عامل، شريط تقدم، إلغاء، ثم `SetSubtitleDelay`/`SetSubtitleSpeed`.

## 4. Anime4K

- `picture.rs` صار مشتركاً بين Windows وLinux، وحُذفت التعريفات المكررة من `linux.rs`.
- `apply_visuals()` يكتب الشيدرات إلى `XDG_CACHE_HOME/NuvioNextGen/mpv-shaders/anime4k-v4`.
- اختبار 720p مع `NUVIO_GTK_TEST_ENHANCE=animeFast`: ‏`glsl-shaders` غير فارغ (Restore/Upscale/AutoDownscale)، ‏`deband=yes`، ‏25 إطاراً سقطت أثناء ترجمة الشيدرات ثم استقرت.
- الإعدادات (Movies/Anime) و`Picture` (denoise/deblur/thin/darken/deband/colors) تُطبَّق عبر `apply_visuals` عند `SetEnhancement`/`SetPicture`/`SetCompare`.

## 5. دورة الحياة

- 10 فتح/إغلاق متتالية على Wayland: لا انهيار.
- `/proc/self/fd`: ‏75 مستقر (يصل 123 أثناء الإغلاق ثم يعود).
- RSS: 313–315 MB ثابتة بعد إضافة `mallopt(M_MMAP_THRESHOLD)` و`malloc_trim(0)` (قبلها كان +8–13 MB لكل دورة بسبب احتفاظ glibc لا تسريب).
- Wayland: `hwdec-current=nvdec-copy` على Intel Iris Xe (CUDA عبر بطاقة منفصلة).

## 6. غير مُتحقق

- [ ] لقطة شاشة أصلية على Wayland (قيود GNOME).
- [ ] أجهزة AMD/NVIDIA مختلفة و4K.
- [ ] `MPV_RENDER_PARAM_WL_DISPLAY`/`X11_DISPLAY`: لم تُحتَج (التسريع العتادي يعمل)، تُضاف عند الحاجة عبر `NUVIO_GTK_DISPLAY_PARAMS=1` إن ظهر فشل على جهاز آخر.
- [ ] مزامنة بالصوت على فيلم حقيقي بكلام (اختُبر المسار كاملاً على موجة بلا كلام ⇒ `NoMatch`).

## 7. مفاتيح الاختبار

| المتغير | الأثر |
|---|---|
| `NUVIO_GTK_TEST_FILE` | يفتح ملف فيديو بعد الإقلاع |
| `NUVIO_GTK_DIAG=1` | سجل t/duration/hwdec/dropped + قراءة FBO مرة واحدة |
| `NUVIO_GTK_CYCLES=N` | فتح/إغلاق N مرة ثم إغلاق النافذة |
| `NUVIO_GTK_TEST_ENHANCE=animeFast` | تفعيل Anime4K بلا قائمة |
| `NUVIO_GTK_TEST_SUBTITLE` | تحميل SRT محلي لاختبار المزامنة بالصوت |
| `NUVIO_GTK_TEST_EAR_SYNC=1` | بدء المزامنة بالصوت تلقائياً بعد 3 ثوانٍ |
