# الخطة المتبقية — NuvioAstragtk4

> **المشروع:** `D:\opencode\NuvioAstragtk4`
> **آخر تحديث:** 28 نوفمبر 2026
> **النطاق:** كل ما تبقّى بعد نقل النواة وإضافة مشغل GTK4.
> **المرجع التفصيلي:** `phase1_gtk4_migration.md` … `phase4_gtk4_migration.md`

---

## 0. مراجعة التصميم الحالي (الفرع الرئيسي) — 29 نوفمبر 2026

> روجعت واجهة `apps/nuvio-desktop/web/src` في الفرع الرئيسي `/run/media/ahmed/01D968DC5FB2AFA0/opencode/NuvioAstra` (قراءة فقط). الخطة القديمة كانت مبنية على تصميم أقدم؛ هذه هي الفروقات التي يجب أن يتبعها مشروع GTK4.

### 0.1 التنقل

| العنصر | التصميم الحالي | الخطة القديمة |
|---|---|---|
| التبويبات | **الرئيسية، TV، البحث، المكتبة** | الرئيسية، البحث، استكشف، المكتبة، البث المباشر |
| الإعدادات | زر منفصل أسفل الشريط فوق البروفايل | عنصر ضمن القائمة |
| استكشف | **حُذف كتبويب**؛ صار داخل البحث (كتالوجات/تصنيفات عند ترك الحقل فارغاً) | شاشة `discover` مستقلة |
| الترتيب | الشريط 84px ويتمدد إلى 196px عند المرور (كما هو) | مطابق |
| الشعار | صورة `nuvio-astra-128.png` + الاسم عند التمدد | حرف «N» |
| البروفايل | زر صورة يفتح قائمة منبثقة (تبديل/إدارة) | يفتح شاشة البروفايلات كاملة |

### 0.2 البروفايلات عند الإقلاع

- «من يشاهد؟» تظهر فقط إذا كان على الجهاز **أكثر من بروفايل** (`needChooser`).
- إذا كان البروفايل النشط محمياً بـ PIN تظهر **شاشة قفل** له أولاً (LockScreen)، لا شبكة البروفايلات.
- بروفايل واحد غير محمي ⇒ الدخول مباشرة للرئيسية.
- قائمة الصورة الرمزية تعرض البروفايلات + «إدارة البروفايلات» + الحالي بعلامة.
- صورة البروفايل: رابط صورة (يدعم GIF) ثم صورة كتالوج الحساب ثم الحرف الأول على اللون.

### 0.3 الرئيسية

- **HeroCarousel**: حتى 8 عناوين من كتالوجات البطل، تبديل تلقائي كل 8 ثوانٍ (3.5s في كود الواجهة الحالي)، أسهم ونقاط، تلاشي، وتحميل صور الشريحة الحالية والمجاورة فقط.
- صفوف تُحمَّل عند الاقتراب من العرض (lazy)، وليس كلها دفعة واحدة.
- كل صف فيه **«عرض الكل»** (`SeeAll`) مع ترقيم.
- صفوف المجموعات (`CollectionRow`) تفتح مجلدات (`Folder` screen).
- «متابعة المشاهدة»: الحلقات التالية، شارة «الحلقة القادمة/موعد العرض»، إزالة من السجل، أنماط وعرض وترتيب من الإعدادات.
- `ResumePrompt` عند الإقلاع (اختياري) لأحدث عنوان.

### 0.4 البحث

- البحث هو أيضاً **استكشاف**: عند حقل فارغ يعرض كتالوجات الإضافات القابلة للاستكشاف، الأنواع، والتصنيفات؛ حفظ آخر كتالوج لكل بروفايل، ترقيم لا نهائي مع منع تكرار الصفحات، وفلتر «إخفاء غير الصادر».
- أثناء الكتابة: debounce 220ms، نتائج كل إضافة تظهر فور وصولها (`search_stream`)، فلترة مؤقتة من نتائج استعلام أقصر، كاش للجلسة، وآخر 12 بحثاً.

### 0.5 التفاصيل والإعدادات

- التفاصيل: أقسام قابلة للضبط (ترتيب/إظهار)، خلفية الشاشة، «مشابه»، «وضع علامة مشاهدة»، تريلر، طاقم/استوديوهات/شبكات تفتح صفحات TMDB، والمصادر تُطلب فقط عند الفتح.
- الإعدادات: مجموعات (الحساب والبروفايل، المظهر، المحتوى، المشغل، الخدمات، البيانات…) وأقسام: account, data, home, layout, details, collections, sources, addons, plugins, playback, watching, controls, p2p, downloads, audio, subtitles, services, servers, debrid, updates.
- التطبيق الرئيسي متعدد اللغات (`i18n`، الافتراضي برتغالي). مشروع GTK4 حاليًا عربي فقط بقرار سابق (انظر 5.4).

### 0.6 ما تغيّر في كود GTK4 نتيجة المراجعة

- حُذف تبويب «استكشف» من `NavRoute` ومن `content_stack`.
- أُعيد ترتيب التبويبات: الرئيسية، البث المباشر، البحث، المكتبة؛ والإعدادات أسفل الشريط.
- أُضيف شعار التطبيق (`assets/nuvio-astra-128.png`).
- منطق الإقلاع: قفل البروفايل النشط المحمي أولاً، ثم «من يشاهد؟» فقط عند تعدد البروفايلات.
- قائمة البروفايل المنبثقة من الصورة الرمزية (تبديل/إدارة) — أُنجزت.
- نُقلت الهوية البصرية كاملة للشاشات الموجودة (انظر `DESIGN_PORT.md`): الألوان، الزوايا، البطاقات الدائرية، Hero carousel، أزرار بيضاء/زرقاء.

---

## 0.1 لقطة الوضع الحالي

### تم فعلياً

| العنصر | الحالة |
|---|---|
| `crates/nuvio-app` | ✅ موجود |
| نقل `services/` (31 ملفاً) | ✅ |
| نقل `streams.rs` | ✅ |
| نقل `audio_sync.rs` | ✅ |
| `AppCore` بلا Tauri/GTK | ✅ |
| `api::home_view / catalog_page / search_all / details / tmdb_person` | ✅ |
| `nuvio-player::render_gl` | ✅ المصدر |
| `Mpv::raw_handle` + `Player::open_headless` | ✅ المصدر |
| `apps/nuvio-gtk4` (Cargo + main + player + CSS) | ✅ المصدر |
| استبدال `epoxy` بـ `glow` + `gl_loader` | ✅ |
| `cargo check -p nuvio-app` | ✅ |
| `cargo check -p nuvio-desktop` | ✅ |
| بناء GTK4 على Linux | ✅ debug + release |
| مشغل Wayland/X11 | ✅ (فيديو + hwdec + دورة حياة) |
| Anime4K على Linux | ✅ |
| مزامنة الترجمة بالصوت | ✅ (المسار كامل؛ لم يُجرَّب على فيلم بكلام) |
| `account` + PIN في `nuvio-app` | ✅ |
| `image_loader` + Sidebar + WhoIsWatching + Home | ✅ |
| شاشات المرحلة 3 | ❌ |
| شاشات المرحلة 4 | ❌ |
| التغليف | ❌ |

### الملفات التي لم تُنقل بعد من Tauri

| الملف | السبب | المرحلة |
|---|---|---|
| `account.rs` | يعتمد `AppHandle`/`Window` | 2 |
| `manage.rs` | أوامر Tauri + منطق إضافات | 2 / 4 |
| `playlists.rs` | تخزين M3U + `AppState` | 4 |
| `sources.rs` | آخر رابط + `AppState` | 3 |
| `simkl.rs` | توكن + device flow | 4 |
| `mdblist.rs` | مفتاح + device flow | 4 |
| `tmdb.rs` | أوامر حول `services::tmdb` | 3 |
| `debrid.rs` | أوامر حول `services::debrid` | 3 / 4 |
| `discord.rs` | presence | 4 |
| `watching.rs` | ترجمات/تخطي/autosync | 3 |
| `p2p.rs` | `AppState` + `StreamItem` | 3 |

> القاعدة: **لا تحذف ملفاً من Tauri قبل وجود مقابل عامل في `nuvio-app` + اختبار.**

---

## 1. المرحلة 1 — إغلاق المشغل (أولوية P0)

الهدف: أول بناء ناجح على Linux وتشغيل فيديو حقيقي على Wayland وX11.

### 1.1 بناء Linux

```bash
cd /mnt/d/opencode/NuvioAstragtk4/apps/nuvio-gtk4
cargo build --release 2>&1 | tee /tmp/gtk4-build.log
```

المتوقع أول مرة: أخطاء أنواع GTK/glib بسيطة. أصلحها بالترتيب:

- [x] `gtk4`/`glib` API mismatches.
- [x] `Button::set_icon_name` / `FileDialog` / `GestureClick`.
- [x] `glow::Context` + `gl_loader` symbols.
- [x] `Player: Send + Sync` (خيط التحكم يملك `Arc<Player>`).
- [x] `nuvio-player` بدون `gtk3-embed`.

### 1.2 اختبار الرسم

- [x] Wayland: `GDK_BACKEND=wayland`.
- [x] X11: `GDK_BACKEND=x11`.
- [x] الفيديو غير مقلوب (`NUVIO_GTK_FLIP_Y=0/1`).
- [x] تغيير الحجم لا يشوّه الإطار.
- [x] `mpv_render_context_free` قبل `mpv_terminate_destroy` (سجل التشخيص).

### 1.3 المشغل الكامل

- [x] شريط التقديم يعمل بالسحب والإفلات دون قفزات.
- [x] الصوت/كتم/السرعة.
- [x] قوائم الصوت والترجمة مبنية من `PlayerSnapshot.tracks`.
- [x] تأخير الترجمة/الصوت.
- [x] ملء الشاشة + Esc.
- [x] إخفاء المؤشر والأزرار بعد 3 ثوانٍ.
- [x] Spinner عند التخزين المؤقت.
- [x] لوحة خطأ عند فشل الرابط.

### 1.4 مزامنة الترجمة بالصوت

- [x] زر «مزامنة بالصوت» في قائمة الترجمة.
- [x] `nuvio_app::audio_sync::sync_by_ear` على خيط عامل.
- [x] شريط تقدم + إلغاء (`AtomicBool`).
- [x] تطبيق `SetSubtitleDelay`/`SetSubtitleSpeed` بعد `Outcome::Found`.

### 1.5 Anime4K

- [x] تفعيل `picture.rs` على Linux (وحدة مشتركة جديدة `levels.rs`).
- [x] إزالة تعريفات `Enhancement`/`Motion`/`Picture` المكررة من `linux.rs`.
- [x] `apply_visuals()` عند `SetEnhancement`/`SetPicture`/`SetCompare` وعند `file-loaded`.
- [x] كتابة الشيدرات إلى `XDG_CACHE_HOME/NuvioNextGen/mpv-shaders/anime4k-v4`.
- [x] اختبار: `glsl-shaders` غير فارغ بعد الاختيار.

### 1.6 Hardware decode

- [x] اختبر `hwdec-current` على Intel (nvdec-copy).
- [ ] AMD/NVIDIA: يلزم جهاز آخر (المسار جاهز؛ لم يحتج WL/X11 display params).
- [x] لم يُحتج إلى `WL_DISPLAY`/`X11_DISPLAY` على هذا الجهاز (موثّق في `PHASE1_RESULTS.md`).
- [ ] `NUVIO_GTK_DISPLAY_PARAMS=1`: مؤجّل حتى يظهر فشل فعلي.

### 1.7 دورة الحياة

- [x] فتح/إغلاق 10 مرات دون انهيار.
- [x] `ls /proc/<pid>/fd | wc -l` مستقر (75).
- [x] RSS ثابت (313–315 MB؛ `mallopt` + `malloc_trim`).
- [x] `ldd target/release/nuvio-gtk4 | grep -E 'gtk-3|webkit2gtk'` فارغ.

**بوابة M1:** فيديو يعمل على Wayland وX11 + إغلاق آمن.

---

## 2. المرحلة 2 — الحساب، البروفايلات، الشريط الجانبي، الرئيسية

### 2.1 نقل الحساب و PIN إلى `nuvio-app`

- [x] `crates/nuvio-app/src/account.rs`:
  - `PinGate`
  - `server_config()`
  - `ensure_unlocked()`
  - `verify_pin` wrapper (يُستدعى مباشرة عبر `core.account`)
- [x] أضف `NUVIO_SUPABASE_*` إلى `crates/nuvio-app/build.rs` (مثل `apps/nuvio-desktop/build.rs`).
- [x] أضف إلى `AppCore`:
  ```rust
  pub account: Arc<nuvio_sync::Engine>,
  pub pin_gate: Mutex<account::PinGate>,
  ```
- [x] `AppCore::new()` ينشئ `Engine` بنفس وسائط `main.rs`.
- [x] اترك أوامر Tauri في `account.rs` كأغلفة رقيقة (لم تُعدّل؛ ستنقل في مرحلة لاحقة).

### 2.2 `image_loader.rs`

- [x] إنشاء `apps/nuvio-gtk4/src/gtk_ui/image_loader.rs`.
- [x] كاش `XDG_CACHE_HOME/NuvioNextGen/gtk-images` بمفتاح SHA-256.
- [x] `reqwest::blocking` في خيط عامل (النتيجة عبر قناة + `timeout_add_local`، لأن `Picture` غير `Send`).
- [x] `gdk4::Texture::from_bytes`.
- [x] حد أقصى للكاش (512 MB / 30 يوماً) + تنظيف عند الإقلاع.

### 2.3 الشريط الجانبي

- [x] `gtk_ui/sidebar.rs` مع `NavRoute` (بدون Discover، حسب التصميم الحالي).
- [x] 84px ← 196px عند المرور.
- [x] التبويبات بالترتيب الحالي: الرئيسية، البث المباشر، البحث، المكتبة.
- [x] الإعدادات زر منفصل أسفل الشريط فوق البروفايل.
- [x] أيقونات: `go-home-symbolic`, `tv-symbolic`, `system-search-symbolic`, `folder-videos-symbolic`, `emblem-system-symbolic`.
- [x] شعار التطبيق `assets/nuvio-astra-128.png` والاسم عند التمدد.
- [x] زر البروفايل + الصورة الرمزية (يفتح قائمة منبثقة).
- [x] قائمة بروفايل منبثقة (تبديل/إدارة) من الصورة الرمزية.

### 2.4 بوابة البروفايلات

- [x] `gtk_ui/screens/profiles.rs`.
- [x] الإقلاع: قفل البروفايل النشط المحمي أولاً، و«من يشاهد؟» فقط عند >1 بروفايل.
- [x] `core.app_store.profiles()?`.
- [x] `set_active_profile(index)?` مع معالجة `ProfileError`.
- [x] PIN عبر `core.account.verify_pin(index, pin).await`.
- [x] لا تخزين PIN في `Profile`.
- [x] دعم صور `avatar_url` من الكاش، وإلا الحرف الأول على لون البروفايل.

### 2.5 الرئيسية

- [x] `gtk_ui/screens/home.rs`.
- [x] `nuvio_app::api::home_view(&core).await?`.
- [x] Hero من `hero_sources` (مع بديل: أول كتالوج).
- [x] `continue_watching` من `HomeView` (مبني على `library::continue_watching`).
- [x] لكل `HomeRow`: `nuvio_app::api::catalog_page(&core, &row.key, None, None).await?`.
- [x] `PosterCard` كدالة مساعدة في `components.rs`.
- [x] HeroCarousel (حتى 8 عناوين، تبديل تلقائي 8 ثوانٍ، أسهم/نقاط).
- [ ] `CollectionRow` + شاشة `Folder` عند `row.collection`.
- [ ] تحميل الصفوف عند الاقتراب من العرض (lazy) بدل تحميل 10 صفوف دفعة واحدة.
- [ ] «عرض الكل» (`SeeAll`) لكل صف + الترقيم.
- [ ] `ResumePrompt` عند الإقلاع (اختياري).
- [ ] أنماط/ترتيب «متابعة المشاهدة» من الإعدادات.

### 2.6 تركيب الشل

- [x] `root_stack`: `shell` / `player` / `profiles`.
- [x] `content_stack`: home/livetv/search/library/settings/details (بدون discover).
- [x] ربط `Sidebar` بالـ stack.
- [x] `window.connect_close_request` يغلق المشغل.

**بوابة M2:** اختيار بروفايل + PIN + Home حقيقي + تنقل جانبي.

---

## 3. المرحلة 3 — التفاصيل، المصادر، TMDB، البحث والمكتبة

### 3.1 نقل تشغيل المصادر

- [x] `crates/nuvio-app/src/playback.rs`:
  - `resolve_stream(core, key)`.
  - Debrid على `services::debrid`.
  - P2P على `p2p` المنقول.
  - YouTube على `core.youtube`.
  - Relay عبر `nuvio_core::relay`.
- [x] انقل `p2p.rs` إلى `nuvio-app` واجعل أوامر Tauri أغلفة.
- [x] انقل `sources.rs` (آخر رابط) إلى `nuvio-app`.
- [x] `play_resolved()` في `GtkApp` يستخدم `PlayerSession`.
- [x] تتبع التقدم: `core.progress.start/observe/finish`.

### 3.2 نافذة المصادر

- [x] `gtk_ui/screens/streams.rs`.
- [x] `services::streams::search(&core.client, &core.streams, ...)`.
- [x] شرائح حسب `addon_name`.
- [x] شارات `services::badges`.
- [x] حالة P2P.
- [x] اختيار المصدر → `resolve_stream` → `play_resolved`.

### 3.3 شاشة التفاصيل

- [x] `gtk_ui/screens/details.rs`.
- [x] `nuvio_app::api::details(&core, content_type, id).await?`.
- [x] خلفية + بوستر + وصف + تقييمات.
- [x] `services::mdblist::ratings(...)`.
- [ ] تريلر: انقل `trailer.rs` إلى `nuvio-app`.
- [x] المفضلة `app_store.toggle_favorite`.
- [x] المواسم/الحلقات + `PlaybackItem`.
- [ ] طاقم التمثيل: `tmdb_person` عند توفر `person_id`.

### 3.4 كيانات TMDB

- [ ] `gtk_ui/screens/tmdb_entity.rs`.
- [ ] `nuvio_app::api::tmdb_person(&core, person_id).await?`.
- [ ] `company_titles` للاستوديوهات.
- [ ] `FlowBox` + تحميل تدريجي.

### 3.5 البحث (ويشمله استكشف) والمكتبة

- [x] `search.rs`: `nuvio_app::api::search_all`, debounce 220ms (لا 300)، إلغاء/تجاهل الطلب الأقدم.
- [x] **استكشف داخل البحث** (ليس شاشة منفصلة): `services::discover::sources/page`، اختيار الكتالوج لكل بروفايل، الأنواع، التصنيفات، ترقيم لا نهائي مع منع تكرار الصفحات، وفلتر «إخفاء غير الصادر».
- [ ] نتائج متدفقة لكل إضافة عند وصولها، فلترة مؤقتة من نتيجة أقصر، كاش جلسة، وآخر 12 بحثاً.
- [x] `library.rs`: `app_store.favorites`, `app_store.progress`, `library::history`.
- [x] إزالة المفضلة/السجل.
- [ ] `SeeAll` + الترقيم.

**بوابة M3:** تشغيل مصدر حقيقي من نافذة المصادر + تفاصيل + TMDB + بحث.

---

## 4. المرحلة 4 — Live TV، الإعدادات، التغليف

### 4.1 البث المباشر و M3U

- [x] `gtk_ui/screens/livetv.rs` (شبكة قنوات + بحث + تصنيفات).
- [x] `services::livetv::load(&core.client, &manifests).await` + قنوات احتياطية.
- [x] بحث + تصنيفات.
- [x] `M3uDialog`: اسم + رابط + استيراد وحفظ القوائم.
- [ ] تخزين `playlists.json` في مجلد بيانات `nuvio-app`.
- [ ] `services::m3u::parse/channels/stream_payload`.
- [ ] EPG عبر `core.epg.cached/update` أو `services::matches::load`.
- [ ] المباريات `services::matches::load`.

### 4.2 الإعدادات

- [x] `gtk_ui/screens/settings.rs` (`GtkStack` + قائمة جانبية) بمجموعات التصميم الحالي:
  - الحساب والبروفايل: `account`, `data` (مع إدارة البروفايلات وخيار «من يشاهد؟ عند الإقلاع»).
  - المظهر: `home`, `layout`, `details`, `collections`.
  - المحتوى: `addons`, `plugins`.
  - المشغل: `playback`, `watching`, `controls`, `p2p`, `downloads`, `audio`, `subtitles`.
  - الخدمات: Trakt/Simkl/MDBList/TMDB/TorBox/Debrid/Servers/Discord.
  - البيانات: النسخ الاحتياطي والاستعادة (`data`).
  - التحديثات + «المتبقي» (`updates`, `pending`).
- [x] Addons: تثبيت/حذف/تفعيل عبر `AppStore` + `addons::fetch_manifest`.
- [x] Plugins: إضافة/تحديث/حذف مستودعات + مفاتيح السكريبتات + سجل (`core.plugins.*`).
- [x] Collections: `services::collections` (محرر بصري + JSON — انظر `COLLECTIONS_EDITOR.md`).
- [x] Details: علامة مشاهدة + أقسام قابلة للضبط (`ProfileSettings.meta_screen` — انظر `DETAILS_WATCHED.md`).
- [x] Library: إزالة عنصر السجل · Home: SeeAll/ترقيم · Profiles: إدارة متقدمة · Parental: تحذيرات + PIN (انظر `REMAINING_CLOSEOUT.md`).
- [x] Deep links nuvio:// + Simkl PKCE · [x] i18n أساسي (ar/en/pt) · [x] تفاصيل البروفايل/الكتالوج (انظر `DEEP_LINKS_I18N.md`).
- [ ] Playback: `ProfileSettings.player` (+ HeroCatalogs، PosterCardStyle، SourceSettings).
- [x] Debrid: تحرير كامل (مفاتيح/تفعيل/اختيار مزوّد).
- [x] Tracking (device flow):
  - Trakt: `services::tracking`.
  - Simkl: `services::simkl` + توكن `simkl.rs`.
  - MDBList: `services::mdblist` + `tracking::mdblist_*`.
- [x] Discord: `services::discord` + `presence`.
- [x] Account: حالة الحساب/المزامنة.

### 4.3 التغليف

- [x] `packaging/linux/build-deb-gtk4.sh`: `Depends: libgtk-4-1, libmpv2 | libmpv1, libssl3`.
- [x] `packaging/linux/build-appimage-gtk4.sh`: `apps/nuvio-gtk4/target/release/nuvio-gtk4`.
- [x] `.desktop` + أيقونة.
- [x] لا `webkit2gtk`.
- [ ] `THIRD_PARTY_NOTICES`: إضافة قسم GTK4/glow (libmpv وAnime4K موجودان).

### 4.4 المتبقي من التكافؤ

- [ ] Servers (Plex/Silo): `services::servers`.
- [ ] التنزيلات: `services::downloads`.
- [ ] Party / Watch sync.
- [ ] PiP: نافذة GTK4 أصلية.
- [ ] Updater / Deep links: `nuvio://`.
- [ ] الرقابة الأبوية: `services::parental`.
- [x] تخطي المقدمة/النهاية: `services::segments` + زر في المشغل.
- [ ] الخطوط: `services::fonts`.
- [ ] آخر مصدر: `sources.rs` المنقول.
- [ ] Bench/Self-test/UI-test: Harness GTK4.

**بوابة M4:** Live TV + M3U + EPG + إعدادات كاملة + `.deb`/AppImage.

---

## 5. العمل العرضي المطلوب (Cross-cutting)

### 5.1 ناقل أحداث بديل عن Tauri emit

```rust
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

- `GtkEventSink` يوزّع على `glib::MainContext`.
- `TauriEventSink` يحوّل إلى `app.emit`.
- استبدل `Emitter` في الخدمات تدريجياً.

### 5.2 الإعدادات

- قراءة/كتابة `ProfileSettings` عبر `AppStore` فقط.
- `ControlsSettings` / `AudioSettings` / `BufferSettings` → حقول Rust.

### 5.3 الصور والكاش

- كاش واحد (`gtk-images`).
- إلغاء الطلب عند إغلاق الشاشة.
- حد أقصى للحجم.

### 5.4 اللغة

- الشاشات الحالية عربية مباشرة.
- إن أردت تكافؤاً مع الويب: أضف `i18n` بسيط (`HashMap<&str, &str>`) أو `rust-i18n`.
- لا تخلط النصوص العربية والإنجليزية في نفس الشاشة.

### 5.5 CI

- [ ] Linux job: `cargo build --manifest-path apps/nuvio-gtk4/Cargo.toml`.
- [ ] `ldd` check.
- [ ] Windows job: `cargo check -p nuvio-app -p nuvio-desktop`.
- [ ] `cargo fmt --check` للملفات الجديدة فقط.

---

## 6. ترتيب التنفيذ المقترح

| المعلم | المهام | بوابة القبول |
|---|---|---|
| M1 | 1.1–1.7 | فيديو Wayland + X11 |
| M2 | 2.1–2.6 | بروفايل + Home |
| M3 | 3.1–3.5 | تفاصيل + مصادر + TMDB + بحث |
| M4 | 4.1–4.2 | Live TV + إعدادات |
| M5 | 4.3–4.4 | تغليف + تكافؤ |
| M6 | 5.1–5.5 | CI + توثيق |

> لا تبدأ M2 قبل نجاح M1؛ أي خطأ في `render_gl` أو دورة الحياة سيظهر في كل الشاشات لاحقاً.

---

## 7. المخاطر

| الخطر | التخفيف |
|---|---|
| GTK4 + libmpv على Wayland | اختبار مبكر، `WL_DISPLAY` عند الحاجة |
| `Player` غير `Sync` | `Mutex<Player>` في خيط التحكم |
| `glow` لا يجد دوال | `gl_loader`: EGL → GLX → dlsym |
| Anime4K ثقيل | يدوي فقط + مراقبة الإسقاط |
| تسريب الصور | كاش محدود + إلغاء |
| نقل `account` يكسر Tauri | أغلفة رقيقة + اختبارات |
| تعارض العربية/الإنجليزية | قرار لغة واحد قبل M2 |

---

## 8. أوامر التحقق

```bash
# Windows
cargo check -p nuvio-app -p nuvio-desktop

# Linux — المشروع الجديد
cd /mnt/d/opencode/NuvioAstragtk4/apps/nuvio-gtk4
cargo build --release
NUVIO_GTK_TEST_FILE=/path/clip.mp4 cargo run --release

# لا GTK3/WebKit
ldd target/release/nuvio-gtk4 | grep -E 'gtk-3|webkit2gtk' || echo OK

# الحزمة القديمة (مرجع)
cd /mnt/d/opencode/NuvioAstragtk4
cargo check -p nuvio-desktop
```

---

## 9. Checklist نهائي

- [x] M1: مشغل GTK4 يعمل على Wayland وX11.
- [x] M1: مزامنة الصوت + Anime4K.
- [x] M2: `account`/PIN في `nuvio-app`.
- [x] M2: Sidebar + WhoIsWatching + Home.
- [ ] M3: Details + Streams + Debrid/P2P + TMDB.
- [ ] M3: Search (with Discover inside) + Library.
- [ ] M4: Live TV + M3U + EPG + Matches.
- [ ] M4: Settings كاملة (Addons/Plugins/Collections/Debrid/Tracking/Discord/Account).
- [ ] M4: `.deb` + AppImage بلا WebKit.
- [ ] M2: «عرض الكل» + مجلدات المجموعات (قائمة البروفايل وHeroCarousel أُنجزا).
- [ ] M5: Servers/Downloads/Party/PiP/Updater/Parental/Skip.
- [ ] CI Linux + Windows.
- [x] `PHASE1_RESULTS.md` محدّث بنتائج Linux.
