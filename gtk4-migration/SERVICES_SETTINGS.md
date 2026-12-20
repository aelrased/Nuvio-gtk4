# إعدادات الخدمات — اكتمل (29 نوفمبر 2026)

نُقلت صفحة «الخدمات» من التطبيق الأصلي (`/run/media/ahmed/01D968DC5FB2AFA0/opencode/NuvioAstra`
— `web/src/components/TrackingCredentialsPanel.tsx` و`web/src/screens/Settings.tsx`) إلى GTK4.

## الملفات

| الملف | الدور |
|---|---|
| `apps/nuvio-gtk4/src/gtk_ui/screens/services_settings.rs` | واجهة الخدمات بالكامل |
| `apps/nuvio-gtk4/src/gtk_ui/screens/settings.rs` | قسم «الخدمات» + صفحة Debrid |
| `apps/nuvio-gtk4/src/gtk_ui/style.css` | أنماط بطاقات المزوّدين ورمز الجهاز |
| `crates/nuvio-app/src/services/mod.rs` | إعلان `pub mod simkl` (كان ملفه موجوداً غير مُعلَن) |

## ما الذي يعمل الآن

### التتبّع — Trakt / Simkl / MDBList (device flow)

- إدخال وحفظ معرّف العميل (Trakt + Simkl) وسرّ العميل (Trakt) لكل بروفايل عبر
  `AppStore::set_tracking_credential`. القيم المبنية في وقت البناء (`NUVIO_TRAKT_CLIENT_ID`,
  `NUVIO_TRAKT_CLIENT_SECRET`, `NUVIO_SIMKL_CLIENT_ID`, `NUVIO_MDBLIST_CLIENT_ID`) تظل احتياطية.
- زر «الاتصال» يبدأ تدفق الجهاز ويعرض رمز المستخدم ورابط التفعيل مع زر نسخ، ثم يستطلع
  الموافقة كل `interval` ثانية عبر `glib::timeout_add_local` (مؤقت قابل للإلغاء).
  - Trakt: `tracking::trakt_start` / `trakt_poll` — الرمز والتوكن يبقيان في مستندات Rust.
  - MDBList: `tracking::mdblist_start` / `mdblist_poll`.
  - Simkl: `simkl::device_code` / `device_poll` (OAuth V2)، ويُحفظ التوكن الناتج في
    `AppStore::set_tracking_token(profile, "simkl", …)` حتى يراه `tracking::connected`
    و`sync_watched` و`resume`.
- بعد الاتصال: «مزامنة المشاهدة» (`tracking::sync_watched`) و«فصل الاتصال».
- مصدَرا «المكتبة» و«تقدّم التشغيل» يعرضان الخدمات المتصلة فقط ويحفظان في
  `player.library_source` / `player.progress_source`.

### Discord

مفتاح «حضور Discord أثناء التشغيل» يكتب `discord_rpc_enabled` ويُفرّغ الحضور فور تعطيله
عبر `discord::publish(None)`.

### MDBList Ratings

`mdblist::view` / `mdblist::update`: تفعيل، مفتاح API، والمفاتيح الثمانية للمزوّدين
(IMDb, TMDB, Rotten Tomatoes, Metacritic, Trakt, Letterboxd, Audience, MyAnimeList).

### Debrid (تحرير)

صفحة مستقلة «Debrid» مبنية على `debrid::view` / `debrid::update`:

- تفعيل حل الروابط (يُعطّل عند عدم وجود مزوّد متصل).
- لكل مزوّد (TorBox، Real-Debrid، AllDebrid، Premiumize، DebridLink): إدخال مفتاح،
  «استخدام» لتعيين المزوّد النشط، و«إزالة المفتاح».
- المفاتيح تُتحقَّق لدى المزوّد قبل الحفظ، وتُزامن مع بيانات حساب Nuvio لكل بروفايل.

## التحقق

```bash
cd apps/nuvio-gtk4
cargo check                    # ✅
cargo build --release          # ✅
ldd target/release/nuvio-gtk4 | grep -E 'gtk-3|webkit2gtk' && echo FAIL || echo OK  # OK
cd ../.. && cargo test -p nuvio-app --lib   # 94 passed
```

تحقق يدوي (يحتاج مفاتيح OAuth حقيقية): الإعدادات ← الخدمات ← أدخل معرّف Trakt وسرّه ←
«الاتصال بـ Trakt» ← افتح الرابط وأدخل الرمز ← «مزامنة المشاهدة». كرّر لـ Simkl وMDBList،
ثم جرّب «فصل الاتصال». الإعدادات ← Debrid ← الصق مفتاح TorBox ← «استخدام» ← «تفعيل حل روابط Debrid».

## ملاحظات

- لا تظهر الرموز السرية أو التوكنات في الواجهة؛ تُعرض فقط حالة «مهيّأ/متصل».
- التدفق يستخدم نافذة GTK4 ولا يعتمد على WebView أو Tauri.
- `apps/nuvio-desktop` (المرجع القديم) لا يزال يعطي `cargo check --workspace` خطأً سابقاً
  في `watching.rs` (`nuvio_player::player`)؛ لا علاقة لهذه الدفعة به.
