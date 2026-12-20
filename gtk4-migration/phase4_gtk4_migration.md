# المرحلة 4 — البث المباشر وقوائم M3U، الإعدادات المتكاملة، والتغليف

> **تحديث 29 نوفمبر 2026:** أقسام الإعدادات أدناه أوسع في التصميم الحالي: account, data, home, layout, details,
> collections, sources, addons, plugins, playback, watching, controls, p2p, downloads, audio, subtitles,
> services, servers, debrid, updates, pending — في خمس مجموعات. انظر `remaining_plan.md` (0 و4.2).

> **المشروع:** `D:\opencode\NuvioAstragtk4`
> **يعتمد على:** المراحل 1–3
> **المرجع الخام:** `gtk4-migration/reference/phase4_m3u_simkl_raw.md` — يحتوي أسماء دوال غير موجودة، ولا يصلح للتغليف بحزمة Tauri.

---

## 1. ما يجب نقله قبل شاشات المرحلة 4

| الملف الحالي في Tauri | المطلوب |
|---|---|
| `apps/nuvio-desktop/src/playlists.rs` | نقل تخزين M3U (`Playlist`, `stored/save/file`) إلى `nuvio-app::playlists`؛ إبقاء أوامر Tauri أغلفة |
| `apps/nuvio-desktop/src/simkl.rs` | نقل تخزين التوكن وdevice flow إلى `nuvio-app::tracking::simkl` |
| `apps/nuvio-desktop/src/mdblist.rs` | نقل تخزين المفتاح إلى `nuvio-app::tracking::mdblist` |
| `apps/nuvio-desktop/src/discord.rs` | نقل `Presence`/`activity` إلى `nuvio-app::presence` |
| `apps/nuvio-desktop/src/manage.rs` | نقل منطق الإضافة/الحذف إلى `nuvio-app::manage` |
| `apps/nuvio-desktop/src/p2p.rs` | نقل `prepare/prepared_url/stop` إلى `nuvio-app::p2p` |

القاعدة: **لا تستورد `tauri` في `nuvio-app` أو `nuvio-gtk4`.**

---

## 2. البث المباشر

### 2.1 تحميل القنوات

```rust
let manifests = core.manifests();
let list = nuvio_app::services::livetv::load(&core.client, &manifests).await;
// list.channels: Vec<Channel>
// list.categories: Vec<(String, usize)>
```

- العمود الأول: `list.categories`.
- العمود الثاني: `list.channels` مفلترة حسب التصنيف والبحث.
- العمود الثالث: شعار + اسم + EPG + زر تشغيل.

### 2.2 M3U

الواجهات الفعلية:

```rust
let entries = nuvio_app::services::m3u::parse(&text);
let channels = nuvio_app::services::m3u::channels(&playlist, &entries);
let payload = nuvio_app::services::m3u::stream_payload(&entry);
```

التخزين (يُنقل من `playlists.rs`):

```text
<app_data>/playlists.json
```

- `m3u_list` → اقرأ الملف.
- `m3u_add` → اجلب النص (`reqwest`)، تحقق `looks_like_playlist`، خزّن `Playlist { id, name, source }`.
- `m3u_remove` → احذف وأعد القائمة.
- دمج القنوات: `playlists::with_playlists(core, list, reload)` بعد نقله ليأخذ `&AppCore` بدلاً من `&AppState`.

### 2.3 EPG

```rust
let now = /* epoch ms */;
let view = core.epg
    .cached(&channel_key, now)
    .unwrap_or_else(|| nuvio_app::services::epg::EpgView::default());
// أو حدّث من الإضافة:
let fresh = nuvio_app::services::epg::parse_schedule(&text, now, offset_min);
core.epg.update(&channel_key, fresh, now);
```

> `services::epg::for_channel` غير موجود. استخدم `EpgStore::cached/update` أو `services::matches::load` للدليل المجمّع.

### 2.4 المباريات

```rust
let view = nuvio_app::services::matches::load(
    &core.client,
    &manifests,
    &channels,
    &core.epg,
    tz_offset_min,
).await;
```

---

## 3. الإعدادات

### 3.1 الإضافات

المنطق الحقيقي في `services::addons` + `AppStore`:

```rust
let loaded = core.addons.loaded().await?;
let manifest = nuvio_app::services::addons::fetch_manifest(&core.client, &url, true).await?;
core.addons.remember(manifest).await;
```

- التفعيل/التعطيل/الحذف موجود في `manage.rs`؛ انقله إلى `nuvio-app::manage`.
- لا تكرر منطق تخزين الإضافات داخل GTK.

### 3.2 السكربتات

```rust
let view = core.plugins.view(profile);
core.plugins.add(profile, &url).await?;
core.plugins.refresh(profile, &key).await?;
core.plugins.set_enabled(profile, enabled)?;
core.plugins.set_scraper_enabled(profile, &key, enabled)?;
core.plugins.remove(profile, &key)?;
```

### 3.3 المجموعات

```rust
let stored = nuvio_app::services::collections::stored(&core.app_store, profile);
let editable = nuvio_app::services::collections::editable(&stored, &manifests);
let next = nuvio_app::services::collections::apply(&stored, &edits);
core.app_store.set_collections(profile, &next)?;
```

- `CollectionsEditor` في GTK: `ListBox` للمجموعات + مجلدات + مصادر.
- لا تعتمد على `collections_editor_save` Tauri command.

### 3.4 Debrid

```rust
let view = nuvio_app::services::debrid::view(&core.app_store, profile).await;
let view = nuvio_app::services::debrid::update(
    &core.app_store,
    profile,
    nuvio_app::services::debrid::SettingsInput { /* ... */ },
).await?;
let active = nuvio_app::services::debrid::available_codes(&core.app_store, profile);
```

### 3.6 أقسام الإعدادات في التصميم الحالي

| المجموعة | الأقسام |
|---|---|
| الحساب والبروفايل | `account`, `data` (إدارة البروفايلات، «من يشاهد؟ عند الإقلاع»، النسخ الاحتياطي) |
| المظهر | `home`, `layout`, `details`, `collections` |
| المحتوى | `addons`, `plugins` |
| المشغل | `playback`, `watching`, `controls`, `p2p`, `downloads`, `audio`, `subtitles` |
| الخدمات | Trakt/Simkl/MDBList/TMDB/TorBox/Debrid `services`، `servers`، `debrid` |
| أخرى | `updates`, `pending` |

> راجع `Settings.tsx` في الفرع الرئيسي قبل التنفيذ؛ بعض الأقسام مرتبطة بخدمات لم تُنقل بعد.

### 3.5 التتبع

| الخدمة | الواجهة |
|---|---|
| Trakt | `services::tracking::trakt_start/trakt_poll/connected/disconnect/sync_watched` |
| Simkl | `services::simkl::device_code/device_poll/refresh` + تخزين `simkl.rs` المنقول |
| MDBList | `services::tracking::mdblist_start/mdblist_poll` + `services::mdblist` |
| Discord | `services::discord` (الوجود) + `nuvio-app::presence` |

- لا تضع التوكنات في `ProfileSettings`.
- استخدم `nuvio_sync::crypto::protect/unprotect` كما في `addons.rs`.

### 3.6 التحكم

`ProfileSettings.player` و`ProfileSettings.controls` (إن وُجدت) تُقرأ وتُحفظ عبر:

```rust
core.app_store.profile_settings(profile)?
core.app_store.set_profile_settings(profile, settings)?
```

### 3.7 الحساب

```rust
let status = core.account.status();
core.account.sync_now(false).await?;
```

- انقل `account::server_config` و`PinGate` إلى `nuvio-app`.
- لا تستدعِ `AppHandle`.

---

## 4. ربط الشاشات

```rust
content_stack.add_named(&livetv, Some("livetv"));
content_stack.add_named(&settings, Some("settings"));
```

`Settings` = `GtkBox(Horizontal)`:

- يسار: `ListBox` أقسام.
- يمين: `Stack` صفحات.
- كل صفحة `ScrolledWindow` لتجنب القص.

---

## 5. التغليف

### 5.1 بناء Binary

```bash
cd /mnt/d/opencode/NuvioAstragtk4/apps/nuvio-gtk4
cargo build --release
```

### 5.2 `packaging/linux/build-deb.sh`

```text
Package: nuvio-astra
Depends: libgtk-4-1, libmpv2 | libmpv1, libssl3
```

- لا `libwebkit2gtk`.
- ثبّت:
  - `/usr/bin/nuvio-astra`
  - `/usr/share/applications/com.nuvio.astra.gtk.desktop`
  - `/usr/share/icons/hicolor/.../nuvio-astra.png`
  - `/usr/lib/nuvio-astra/` (مكتبات مساعدة إن لزم)

### 5.3 `build-appimage.sh`

```bash
BIN="apps/nuvio-gtk4/target/release/nuvio-gtk4"
```

- `linuxdeploy` + `linuxdeploy-plugin-gtk`.
- لا تنسخ `WebKitWebProcess`.
- افحص:
  ```bash
  ldd AppDir/usr/bin/nuvio-gtk4 | grep -E 'gtk-3|webkit2gtk' && exit 1
  ```

### 5.4 ملف `.desktop`

```ini
[Desktop Entry]
Name=Nuvio Astra
Comment=Movies, series and live TV
Exec=nuvio-astra %U
Icon=nuvio-astra
Terminal=false
Type=Application
Categories=AudioVideo;Video;Player;
StartupWMClass=com.nuvio.astra.gtk
MimeType=x-scheme-handler/nuvio;
```

### 5.5 الترخيص

أضف إلى `THIRD_PARTY_NOTICES`:

- GTK 4 (LGPL-2.1+)
- glow (MIT/Apache-2.0)
- libmpv (GPL/LGPL حسب البناء)
- Anime4K (MIT/Unlicense — موجود)

---

## 6. بوابة القبول النهائية

- [ ] استيراد M3U وعرض القنوات.
- [ ] EPG يظهر لكل قناة.
- [ ] إعدادات الإضافات/السكربتات/المجموعات/Debrid/التتبع تعمل من `AppCore`.
- [ ] Simkl وMDBList يظهران في التتبع.
- [ ] Discord presence يتحدث أثناء المشاهدة.
- [ ] `ldd` لا يحتوي GTK3/WebKit.
- [ ] AppImage و`.deb` يفتحان على Wayland وX11.
- [ ] لا توجد أي أوامر Tauri في `apps/nuvio-gtk4`.
