# المرحلة 3 — التفاصيل، المصادر والتشغيل، كيانات TMDB، البحث والمكتبة

> **المشروع:** `D:\opencode\NuvioAstragtk4`
> **يعتمد على:** المرحلتين 1 و2
> **المرجع الخام:** `gtk4-migration/reference/phase3_tmdb_raw.md` — يحتوي أسماء دوال غير موجودة في المستودع.
>
> **تحديث 29 نوفمبر 2026:** التصميم الحالي في الفرع الرئيسي لا يملك تبويب «استكشف»؛ الاستكشاف صار جزءاً من البحث (حقل فارغ = كتالوجات/أنواع/تصنيفات). انظر [`remaining_plan.md`](remaining_plan.md#0-مراجعة-التصميم-الحالي-الفرع-الرئيسي--29-نوفمبر-2026).

---

## 0. الواجهات الحقيقية التي يجب استخدامها

| ما ورد في المرجع الخام | الواجهة الفعلية |
|---|---|
| `services::meta::fetch_details` | `services::meta::details(client, manifests, content_type, id)` |
| `services::search::search_all` | `services::search::search(client, manifests, query)` |
| `services::discover::load_default` | `services::discover::page(...)` بعد `discover::sources/catalog` |
| `services::tmdb::entity` | `services::tmdb::person_page` / `company_header` / `company_titles` |
| `app_store.saved_items` | `app_store.favorites(profile)` |
| `streams.prepare_from_stream` | غير موجود؛ استخدم `nuvio_p2p` + `p2p.rs` |
| `services::mdblist::ratings` | `services::mdblist::ratings(store, profile, imdb_id, is_series)` |

---

## 1. تشغيل المصدر فعلياً

### 1.1 محلل الروابط

انقل منطق `apps/nuvio-desktop/src/main.rs::stream_play` إلى `crates/nuvio-app/src/playback.rs` (جديد)، لكن بدون `tauri::AppHandle`:

```rust
pub struct ResolvedStream {
    pub url: String,
    pub audio_url: Option<String>,
    pub headers: Vec<(String, String)>,
}

pub async fn resolve_stream(
    core: &AppCore,
    key: &str,
) -> Result<ResolvedStream, String> {
    let stream = core.streams.get(key).ok_or("source not found; search again")?;
    let kind = crate::streams::kind_of(&stream);
    let profile = core.active_profile();
    let direct = stream.playable_direct_url().unwrap_or_default();
    let is_share = services::debrid::is_share_url(direct);
    let use_debrid = matches!(
        kind,
        crate::streams::StreamKind::Torrent | crate::streams::StreamKind::Debrid
    ) || is_share;

    let mut providers = if use_debrid {
        services::debrid::available(&core.app_store, profile)
    } else {
        Vec::new()
    };
    if let Some(id) = stream.forced_debrid.as_deref() {
        providers.retain(|active| active.provider.id() == id);
    }

    let mut resolved = None;
    let mut last_error = None;
    for active in &providers {
        let attempt = if matches!(
            kind,
            crate::streams::StreamKind::Torrent | crate::streams::StreamKind::Debrid
        ) {
            services::debrid::resolve(active, &stream).await
        } else {
            services::debrid::unrestrict_share(active, direct)
                .await
                .ok_or_else(|| "share link not supported by this provider".to_string())
        };
        match attempt {
            Ok(link) => { resolved = Some(link); break; }
            Err(error) => last_error = Some(error),
        }
    }
    if use_debrid && resolved.is_none()
        && (kind == crate::streams::StreamKind::Debrid || is_share)
    {
        return Err(last_error.unwrap_or_else(|| "debrid could not resolve".into()));
    }

    let mut url = if let Some(link) = resolved {
        link
    } else if kind == crate::streams::StreamKind::Torrent {
        crate::p2p::prepare(core, key).await?   // يُنقل من apps/nuvio-desktop/src/p2p.rs
    } else if kind == crate::streams::StreamKind::YouTube {
        let id = stream.yt_id.as_deref()
            .and_then(nuvio_core::youtube::video_id)
            .ok_or("invalid YouTube source")?;
        core.youtube.resolve(&id).await?.video_url
    } else {
        stream.playable_direct_url().ok_or("no playable URL")?.to_string()
    };

    // headers + relay, as in main.rs
    let mut headers = if kind == crate::streams::StreamKind::Torrent {
        Vec::new()
    } else {
        stream.playback_request_headers()
    };
    // ... relay ...
    Ok(ResolvedStream { url, audio_url: None, headers })
}
```

### 1.2 فتح الجلسة

`PlayerSession` (المرحلة 1) يملك `open_headless` ويؤجل `load` حتى ينجح `MpvGlContext`.

```rust
fn play_resolved(&self, resolved: ResolvedStream, title: String) {
    self.close_player();
    let (api, lib) = self.core.ensure_mpv_api()?;
    let request = LoadRequest {
        url: resolved.url,
        headers: resolved.headers,
        start_seconds: 0.0,
        paused: false,
        video: self.core.video_config(),
        audio_url: resolved.audio_url,
    };
    let session = PlayerSession::open(api, self.core.next_session(), &request, sink)?;
    let handle = session.player().raw_mpv_handle();
    self.player_widget.set_title(&title);
    self.player_widget.push_snapshots(rx);
    *self.session.borrow_mut() = Some(session);
    self.stack.set_visible_child_name("player");
    self.player_widget.attach_mpv(lib, handle, move || {
        if let Some(player) = session_slot.borrow().as_ref() { player.load(request); }
    });
}
```

> لا تنسَ `core.clear_relay()` عند الإغلاق، و`progress.finish(...)` قبل إسقاط المشغل.

---

## 2. نافذة المصادر

`gtk_ui/components/streams_dialog.rs`:

- `services::streams::search(&core.client, &core.streams, &content_type, &id, Some(profile))`.
- اعرض `StreamGroup.addon_name` كشرائح تصفية.
- لكل `StreamItem`: `name/title/description`, `tag`, `video_size`, `debrid_provider`.
- الشارات: `services::badges::Rules` + `badges::apply(...)` (راجع التوقيع الفعلي).
- عند النقر: `resolve_stream` ثم `play_resolved`.
- أظهر حالة `p2p` إن كان torrentاً: `core.p2p.status()`.

> لا تستدعِ `play_stream_key` بالشكل الوارد في المرجع الخام؛ يعتمد على `StreamCache` و`P2P` غير موجودين بهذه الأسماء.

---

## 3. شاشة التفاصيل

البيانات:

```rust
// مساعد مشترك في nuvio-app (تفاصيل + بحث + كيانات TMDB)
let meta = nuvio_app::api::details(&core, &content_type, &id).await?;
```

أو مباشرة:

```rust
let manifests = core.manifests();
let meta = nuvio_app::services::meta::details(
    &core.client,
    &manifests,
    &content_type,
    &id,
).await?;
```

- `meta.poster`, `meta.background`, `meta.logo`, `meta.description`, `meta.release_info`, `meta.imdb_rating`.
- `meta.videos: Vec<Video>` للمواسم والحلقات.
- `meta.cast` و`meta.director` (تحقق من الحقول الفعلية في `Details`).

التقييمات:

```rust
let imdb = meta.imdb_id.clone().unwrap_or_default();
let is_series = content_type == "series";
let ratings = nuvio_app::services::mdblist::ratings(
    &core.app_store,
    core.active_profile(),
    &imdb,
    is_series,
).await;
```

- التريلر: انقل منطق `apps/nuvio-desktop/src/trailer.rs` إلى `nuvio-app` (يستخدم `youtube::Extractor`).
- المفضلة:

```rust
core.app_store.toggle_favorite(profile, library_item)?;
```

- زر «شاهد الآن» يفتح `streams_dialog` مع `PlaybackItem` المناسب.

### 3.1 طاقم التمثيل

- `meta.cast` أسماء فقط في بعض الإضافات؛ لا تفترض وجود `person_id`.
- عند توفر `tmdb_id`، افتح `TmdbEntity` عبر `services::tmdb::person_page`.
- إن لم يتوفر معرّف، استخدم البحث النصي كخطة احتياطية.

---

## 4. كيانات TMDB

```rust
let entity = nuvio_app::api::tmdb_person(&core, person_id).await?;
// entity.header, entity.items
```

أو مباشرة:

- `company_header` + `company_titles` للاستوديوهات.
- `MediaType` و`Filters` و`Source` من `services::tmdb`.
- الصور: `image.tmdb.org` مع `image_loader`.

> لا تستخدم `search_all(person_name)` لعرض أعمال شخص؛ نتائجه مختلطة وليست filmography.

---

## 5. البحث (ويشمله استكشاف) والمكتبة

### البحث

```rust
let sections = nuvio_app::services::search::search(
    &core.client,
    &core.manifests(),
    &query,
).await;
```

- دعم البحث الفوري: `SearchEntry` + `glib::timeout_add_local` **220ms** debounce (كما في الواجهة الحالية).
- ألغِ/تجاهل الطلب السابق عبر `generation: Arc<AtomicU64>`.
- اعرض نتائج كل إضافة فور وصولها بدل انتظار أبطأ إضافة (تدفق `search_stream` في Tauri).
- كاش جلسة للاستعلامات + آخر 12 بحثاً.

### الاستكشاف (داخل نفس الشاشة)

```rust
let sources = nuvio_app::services::discover::sources(&core.manifests());
let source = nuvio_app::services::discover::resolve_catalog(&sources, None, None)?;
let page = nuvio_app::services::discover::page(&core.client, source, page_number, language, genre).await?;
```

> تحقق من توقيع `discover::page` الفعلي؛ يختلف عن `load_default` في المرجع.
>
> التصميم الحالي: عند حقل البحث الفارغ تظهر كتالوجات الإضافات القابلة للاستكشاف (`supportsDiscover`)، نوع المحتوى، تصنيفات الكتالوج، والكتالوج المحفوظ لكل بروفايل، مع ترقيم لا نهائي ومنع صفحات مكررة وفلتر «إخفاء غير الصادر».

### المكتبة

```rust
let favorites = core.app_store.favorites(profile)?;
let progress = core.app_store.progress(profile)?;
let history = nuvio_store::library::history(&progress, &watched);
```

- تبويبات: المفضلة | متابعة | السجل.
- إزالة عنصر: `core.app_store.remove_favorite(profile, content_type, id)?`.
- سجل: استخدم دوال `nuvio_store::library`.

---

## 6. الأنماط

```css
.chip { background: #1c1f27; border: 1px solid #2a2e39; border-radius: 999px; padding: 6px 14px; color: #f1f2f5; font-size: 13px; }
.chip.active { background: rgba(61,123,253,.2); border-color: #3d7bfd; }
.stream-row-btn, .episode-row-btn { background: #1c1f27; border: 1px solid transparent; border-radius: 10px; padding: 8px 12px; margin-bottom: 6px; }
.stream-row-btn:hover, .episode-row-btn:hover { background: #262a34; border-color: rgba(47,231,242,.45); }
.stream-name { font-weight: 700; color: #f1f2f5; }
.stream-tag { background: rgba(47,231,242,.16); color: #2fe7f2; border-radius: 6px; padding: 2px 7px; font-size: 11px; font-weight: 700; }
.search-input { background: #1c1f27; border: 1px solid #2a2e39; border-radius: 12px; padding: 8px 14px; color: #f1f2f5; font-size: 15px; }
```

---

## 7. بوابة القبول

- [ ] تشغيل رابط مباشر، Debrid، Torrent، YouTube.
- [ ] فتح/إغلاق المصادر 10 مرات دون تسريب.
- [ ] التفاصيل تعرض التقييمات والتريلر والمواسم.
- [ ] TMDB entity يعرض أعمال الشخص.
- [ ] البحث لا يجمّد الواجهة.
- [ ] المكتبة تعرض المفضلة والسجل من `AppStore`.
