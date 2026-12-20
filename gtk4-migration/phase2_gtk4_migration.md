# المرحلة 2 — النواة المشتركة، الشريط الجانبي، بوابة البروفايلات، والرئيسية

> **المشروع:** `D:\opencode\NuvioAstragtk4`
> **يعتمد على:** المرحلة 1 (`gtk4-migration/phase1_gtk4_migration.md`)
> **المرجع الخام:** `gtk4-migration/reference/phase2_appstate_home_raw.md` — **لا يُنفّذ حرفياً**؛ يحتوي واجهات برمجية قديمة.
>
> **تحديث 29 نوفمبر 2026:** راجع [`remaining_plan.md`](remaining_plan.md#0-مراجعة-التصميم-الحالي-الفرع-الرئيسي--29-نوفمبر-2026). التصميم الحالي حذف تبويب «استكشف» (صار داخل البحث)، ورتّب التبويبات: الرئيسية، TV، البحث، المكتبة، والإعدادات أسفل الشريط. النصوص أدناه حُدّثت حيث يلزم.

---

## 0. حالة التسليم قبل هذه المرحلة

تم بالفعل نقل النواة المشتركة إلى `crates/nuvio-app` والتحقق منها على Windows:

```
crates/nuvio-app/src/
├── lib.rs            # spawn() + إعادة التصدير
├── core.rs           # AppCore: client/store/addons/plugins/streams/progress/p2p/epg/next_up/runtime
├── audio_sync.rs     # منقول من apps/nuvio-desktop
├── streams.rs        # StreamCache + search (منقول)
└── services/         # 29 خدمة منقولة كما هي
```

`apps/nuvio-desktop` يعيد تصديرها:

```rust
pub use nuvio_app::{audio_sync, services, streams};
```

**تم التحقق:** `cargo check -p nuvio-app` و`cargo check -p nuvio-desktop` ينجحان.

---

## 1. ما تضيفه المرحلة 2 إلى `AppCore`

النسخة الحالية من `AppCore` لا تحتوي الحساب ولا منشئ `PinGate`. أضف:

```rust
// crates/nuvio-app/src/core.rs
pub struct AppCore {
    // ... الحقول الحالية
    pub account: Arc<nuvio_sync::Engine>,
    pub pin_gate: Mutex<crate::account::PinGate>,
}
```

وانقل من `apps/nuvio-desktop/src/account.rs`:

- `server_config()`
- `PinGate` (حقوله وحالته)
- أي دوال تحقق لا تعتمد على `AppHandle`

> لا تنقل `account_connect`, `account_sign_up`, `app_ready` كما هي؛ هذه أوامر Tauri. اكتب غلافاً في `nuvio-app` يأخذ `&AppCore` ويعيد DTO.

---

## 2. تحميل الصور غير المتزامن

### `apps/nuvio-gtk4/src/gtk_ui/image_loader.rs`

```rust
use gdk4::Texture;
use gtk4::Picture;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::OnceLock;

static HTTP: OnceLock<reqwest::blocking::Client> = OnceLock::new();

fn client() -> &'static reqwest::blocking::Client {
    HTTP.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .build()
            .expect("image client")
    })
}

fn cache_path(url: &str) -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    let dir = base.join("NuvioNextGen").join("gtk-images");
    std::fs::create_dir_all(&dir).ok()?;
    let mut hasher = Sha256::new();
    hasher.update(url.as_bytes());
    Some(dir.join(format!("{:x}", hasher.finalize())))
}

/// Never blocks the GTK thread.
pub fn load_image_async(picture: &Picture, url: Option<&str>) {
    let Some(url) = url.filter(|value| !value.trim().is_empty()).map(str::to_string) else {
        return;
    };
    let weak = picture.downgrade();
    std::thread::spawn(move || {
        let bytes = cache_path(&url)
            .and_then(|path| std::fs::read(&path).ok().or_else(|| {
                let data = client().get(&url).send().ok()?.bytes().ok()?.to_vec();
                let _ = std::fs::write(&path, &data);
                Some(data)
            }));
        let Some(bytes) = bytes else { return };
        glib::idle_add_once(move || {
            let Some(picture) = weak.upgrade() else { return };
            let bytes = glib::Bytes::from_owned(bytes);
            if let Ok(texture) = Texture::from_bytes(&bytes) {
                picture.set_paintable(Some(&texture));
            }
        });
    });
}
```

**ملاحظات:**

- `Picture::set_paintable` يقبل `Texture` لأنها `Paintable`.
- الحد الأقصى للكاش: 512 MB أو 30 يوماً؛ أضف تنظيفاً عند الإقلاع.
- لا تستخدم `reqwest::blocking` داخل خيط GTK.

---

## 3. الشريط الجانبي

`apps/nuvio-gtk4/src/gtk_ui/sidebar.rs`:

```rust
// التصميم الحالي (الفرع الرئيسي): لا يوجد Discover كتبويب — استكشف داخل البحث.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NavRoute { Home, LiveTv, Search, Library, Settings }

pub struct SidebarWidget {
    pub root: gtk4::Box,
    pub profile_label: gtk4::Label,
}
```

- العرض `84px`، والتمدد إلى `196px` عبر `EventControllerMotion` + `Revealer(SlideRight)`.
- التبويبات بالترتيب: الرئيسية، البث المباشر، البحث، المكتبة. الإعدادات زر منفصل أسفل الشريط فوق البروفايل.
- الأيقونات: `go-home-symbolic`, `tv-symbolic`, `system-search-symbolic`, `folder-videos-symbolic`, `emblem-system-symbolic`.
- الشعار: `assets/nuvio-astra-128.png` + «Nuvio Astra» عند التمدد.
- زر البروفايل أسفل الشريط، يعرض `avatar_url` أو الحرف الأول. التصميم الحالي يفتح **قائمة منبثقة** (تبديل/إدارة)؛ الشاشة الكاملة للاختيار عند الإقلاع فقط.

---

## 4. بوابة البروفايلات (`WhoIsWatching`)

### الواجهات الحقيقية

```rust
let profiles: nuvio_store::profiles::Profiles = core.app_store.profiles()?;
// profiles.active: i64
// profiles.profiles: Vec<nuvio_store::profiles::Profile>
```

اختيار بروفايل:

```rust
core.app_store
    .set_active_profile(index)?   // Result<Result<Profiles, ProfileError>, StoreError>
    .map_err(|_| "profile not found".to_string())?;
```

قفل PIN:

```rust
let pin = core.account.verify_pin(index, &entered).await;
// nuvio_sync::PinResult — تحقق من النوع في crates/nuvio-sync/src/engine.rs
```

- لا تضع PIN في `Profile`؛ التخزين في محرك المزامنة.
- عند `pin_enabled`، اعرض `Entry` + زر دخول.
- عند نجاح التحقق، فعّل البروفايل وأغلق بوابة PIN.
- عند F5/إعادة التشغيل، ابدأ من `profiles` دائماً.

> لا تستخدم `prof.pin_enabled` وحدها للتحقق؛ استخدم `verify_pin` (يدعم التحقق المحلي offline).

---

## 5. الشاشة الرئيسية

### 5.1 بناء الصفوف — الواجهة الفعلية

يمكن الآن استدعاء الملخّص الجاهز بدلاً من تكرار التركيب:

```rust
// على خيط عامل
let home = nuvio_app::api::home_view(&core).await?; // HomeView
// home.hero_enabled, home.hero_sources, home.rows, home.continue_watching
```

`services::home::home_rows` **لا يعيد عناصر الكتالوج**، بل يعيد أوصاف الصفوف:

```rust
pub struct HomeRow {
    pub key: String,          // "<manifestId>:<type>:<catalogId>"
    pub title: String,
    pub addon_name: String,
    pub content_type: String,
    pub catalog_id: String,
    pub supports_pagination: bool,
    pub collection: Option<CollectionView>,
}
```

التدفق الصحيح:

```rust
// على خيط عامل
let loaded = core.addons.loaded().await?;
let settings = core.app_store.profile_settings(loaded.profile)?.home;
let collections_json = core
    .app_store
    .collections(loaded.profile)?
    .unwrap_or_default();
let collections = nuvio_app::services::collections::views(
    &collections_json,
    &loaded.manifests,
    settings.show_catalog_type,
    nuvio_app::services::tmdb::collections_enabled(&core.app_store, loaded.profile),
    nuvio_app::services::tracking::connected(&core.app_store, loaded.profile, "trakt"),
);
let rows = nuvio_app::services::home::home_rows(
    &loaded.manifests,
    Some(&settings),
    &collections,
);
```

ثم لكل صف:

```rust
let page = core.addons.client
    .fetch_catalog_page(manifest, &row.content_type, &row.catalog_id, None, None)
    .await?;
```

> إذا كان `row.collection` موجوداً، اعرض مجلدات المجموعة بدلاً من كتالوج واحد.

### 5.2 متابعة المشاهدة — الواجهة الفعلية

```rust
let progress = core.app_store.progress(profile)?;
let continue_items = nuvio_store::library::continue_watching(
    &progress,
    nuvio_store::library::CONTINUE_WATCHING_LIMIT,
);
```

كل `ProgressEntry` يحتوي:

- `parent_meta_id`, `content_type`, `title`
- `poster`, `background`
- `last_position_ms`, `duration_ms`
- `season_number`, `episode_number`, `episode_title`

النسبة:

```rust
let fraction = if entry.duration_ms > 0 {
    entry.last_position_ms as f64 / entry.duration_ms as f64
} else { 0.0 };
```

> لا تستخدم `app_store.continue_watching(...)`؛ هذه دالة مساعدة في `nuvio_store::library` وليست على `AppStore`.

### 5.3 Hero

- `hero_sources(&manifests, &settings)` يعيد مفاتيح كتالوجات البطل.
- اختر أول عنصر من أول صفحة، واعرض `background` أو `poster`.
- البانر `Overlay` + `Picture(Cover)` + تدرج CSS.
- زر «التفاصيل» يفتح `Details` (المرحلة 3).

### 5.4 الصفوف والمجموعات

- `CollectionRow` = `row.collection`.
- `ContinueWatching` قبل الصفوف.
- `Hero` أعلى الصفحة.
- `FlowBox` أو `GtkBox` أفقي داخل `ScrolledWindow`؛ لا تُنشئ آلاف الـ widgets دفعة واحدة. استخدم تحميلاً تدريجياً (50 بطاقة ثم المزيد عند التمرير).

---

## 6. ربط `GtkApp` بالشاشات

```rust
let content_stack = gtk4::Stack::new();
content_stack.add_named(&home, Some("home"));
content_stack.add_named(&search, Some("search"));
content_stack.add_named(&discover, Some("discover"));
content_stack.add_named(&library, Some("library"));
content_stack.add_named(&livetv, Some("livetv"));
content_stack.add_named(&settings, Some("settings"));

let root_stack = gtk4::Stack::new();
root_stack.add_named(&shell, Some("shell"));
root_stack.add_named(&player.root, Some("player"));
root_stack.add_named(&profile_gate, Some("profiles"));
```

`content_stack`: home / livetv / search / library / settings / details (بدون discover).

قواعد:

- `AppCore` واحد لكل نافذة، يُمرّر كـ `Arc`.
- كل استدعاء خدمة ثقيل على خيط عامل (`std::thread` أو `nuvio_app::spawn`)، ثم `glib::idle_add_once` لتحديث الواجهة.
- لا تلمس GTK من الخيط العامل.

---

## 7. الأنماط

أضف إلى `style.css`:

```css
.hero-shade { padding: 32px 40px; background-image: linear-gradient(90deg, rgba(13,14,18,.94), rgba(13,14,18,.5) 55%, transparent), linear-gradient(0deg, #0d0e12, transparent 50%); }
.hero-title { font-size: 38px; font-weight: 800; color: #fff; }
.hero-imdb { background: #f5c518; color: #111; border-radius: 5px; padding: 2px 7px; font-size: 12px; font-weight: 800; }
.row-title { font-size: 18px; font-weight: 700; color: #f1f2f5; }
.poster-card-btn { background: transparent; border: none; padding: 0; box-shadow: none; }
.card-art { background: #1c1f27; border-radius: 12px; border: 2px solid transparent; overflow: hidden; }
.poster-card-btn:hover .card-art { border-color: #3d7bfd; }
.card-title { font-weight: 600; font-size: 13px; color: #f1f2f5; }
.profile-avatar-ring { border-radius: 999px; border: 3px solid #2fe7f2; overflow: hidden; }
```

> `overflow` غير مدعوم في GTK CSS. استخدم `Picture` مع `ContentFit::Cover` و`border-radius` على الحاوية؛ لا تعتمد على `overflow: hidden`.

---

## 8. بوابة القبول

- [ ] الشريط الجانبي يتوسع/ينكمش بسلاسة.
- [x] «من يشاهد؟» تظهر عند الإقلاع فقط إذا كان هناك أكثر من بروفايل.
- [x] البروفايل النشط المحمي يعرض شاشة قفل PIN أولاً.
- [x] PIN يعمل عبر `verify_pin` وليس مقارنة نصية.
- [x] الرئيسية تعرض Hero + متابعة + صفوفاً حقيقية.
- [ ] HeroCarousel (حتى 8 عناوين) + «عرض الكل» + مجلدات المجموعات.
- [ ] قائمة بروفايل منبثقة من الصورة الرمزية.
- [ ] الصور تُحمّل في خيوط ولا تجمّد الواجهة.
- [ ] لا استدعاء Tauri في أي ملف GTK4.
- [ ] `cargo check -p nuvio-app` و`cargo check -p nuvio-desktop` يظلان ناجحين.
