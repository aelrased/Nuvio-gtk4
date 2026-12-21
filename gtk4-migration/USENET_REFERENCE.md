# مرجع Usenet — VyseTV (المصدر المعتمد)

**المصدر المعتمد:** https://gitlab.com/ayman707-ux/vysetv
مرآة GitHub: https://github.com/ayman700-UX/VyseTV (للقراءة فقط؛ GitLab هو الأصل).
آخر مراجعة: رأس الفرع `main` = `99725e1` (28 نوفمبر 2026، «VyseTV 1.0.4: built-in Usenet…»).
لم يُنقل أي كود Usenet إلى NuvioAstragtk4 بعد.

## البنية عند VyseTV

| الجزء | الملفات | الوظيفة |
|---|---|---|
| محرّك Go | `packages/vyse_usenet/engine/` | يحوّل NZB + إعدادات NNTP إلى بث HTTP قابل للطلب على `127.0.0.1` دون كتابة الفيديو للقرص: يفك yEnc/RAR4-5/7z، PAR2، حفر الثغرات، تجمع اتصالات، كاش NZB، واختيار الملف/الحلقة بالاسم. مرخّص GPL-3.0 مع مكوّنات MIT/BSD (انظر `NOTICE.md`). |
| واجهة المحرّك | `capi/capi.go`, `cmd/libvyse-usenet` | بدء/إيقاف داخل العملية عبر C ABI للمنصات التي تمنع تشغيل ملفات التطبيق. |
| بروتوكول التحكم | `packages/vyse_usenet/README.md`, `engine/internal/engine/server.go` | سطر bootstrap على stdin `{token, certificates, memoryMiB, nzbCacheDir}` ← `{protocol, port}`؛ يتوقف عند إغلاق stdin. `POST /sessions` يفتح NZB؛ `GET /sessions/<id>/diagnostics`؛ `DELETE /sessions/<id>`؛ المسارات `/stream/<id>/…` و`/subtitle/…`؛ كل الطلبات تحمل `Authorization: Bearer <token>`. |
| بحث Newznab | `lib/data/usenet/newznab.dart`, `usenet_search.dart` | كل indexer يُسأل بالتوازي (أو حسب الأولوية كـ fallback)؛ `t=caps`؛ ترقيم؛ احترام cooldown/الحصص؛ مطابقة IMDb/TMDB/TVDB وأنمي عبر ani.zip؛ ترتيب/تصفية؛ كاش 15 دقيقة؛ منع النتائج المكررة؛ شارات حالة. |
| NNTP | `lib/data/usenet/nntp.dart`, `nntp_tuner.dart` | اتصال/تسجيل دخول قياس الحد الأقصى للاتصالات، أسرع منفذ، وأقل عدد يصل للسرعة القصوى (95%). |
| تشغيل | `lib/data/usenet/usenet_play.dart` | من نتيجة البحث إلى `POST /sessions`: مهلة 120s، prefetch، تبديل تلقائي للإصدار التالي عند الفشل، User-Agent قابل للضبط. |
| الإعدادات | `lib/screens/profile/usenet_settings.dart` | مزوّدون، indexers، البحث/الترتيب/الحدود، إحصاءات وتشخيص، إعادة تعيين كاملة. بيانات الاعتماد في keychain الجهاز فقط، لا تُزامن مع الحساب. |

## تفاصيل بروتوكول مهمة (من الكود)

- **صيغة مزوّد NNTP** (`UsenetProvider.serverUrl`):
  `nntps://user:pass@host:port/connections?priority=N`
  المنفذ الافتراضي 563 مع TLS و119 بدونه؛ `connections` 1–4096؛ `priority` 1–5 (الأعلى أولاً،
  والأدنى احتياطي للمقالات المفقودة فقط). ما يصل إلى 64 مزوّداً.
- **طلب الفتح** (`OpenRequest`): `nzbUrl`, `servers[]`, `headers{}`, `fileIdx`, `fileMustInclude`,
  `season`, `episode`, `cacheScope`, `config`. الرد يعطي `id`, `path` (`/stream/...`), `filename`,
  `size`, قائمة `subtitles`, و`startup trace`.
- **إعدادات المحرّك** (`Config`): `profile` = `low-memory|balanced|throughput`،
  `readAhead` 0–512، `maxConnections` 0–4096، `fastMkvStartup`، `fastNzbFetch`، `cacheNzb`،
  `allowPrivateNetwork`، `holeFilling`، `maxMissingArticles` 0–50،
  `maxConsecutiveMissing` 0–10 (≤ `maxMissingArticles`).
- **Indexer**: `apiUrl` + `apiPath` (عادةً `/api`) + `apiKey` + `enabled` + `priority` + `fetchLimit`.
  مفاتيح API لا تظهر في الرسائل أو السجلات أبداً.

## ما أُنجز في NuvioAstragtk4 (29 نوفمبر 2026)

- `crates/nuvio-app/src/services/usenet.rs`: نماذج `Provider` (صيغة `nntps://user:pass@host:port/connections?priority=N`) و`Indexer` و`Settings`، حفظ لكل بروفايل في `AppStore`، عميل Newznab `t=caps` و`t=movie|tvsearch` مع XML آمن (رفض DOCTYPE/entities، حد 4MiB)، و`parse_rss` يستخرج العنوان/NZB/الحجم/IMDb/TVDB/الموسم/الحلقة. 3 اختبارات وحدة.
- `apps/nuvio-gtk4/src/gtk_ui/screens/usenet_settings.rs`: صفحة «Usenet» في الإعدادات مع إضافة/تعديل/حذف مزوّدي NNTP وindexers، تفعيل عام، وبحث تجريبي يعرض النتائج.
- **ربط المحرّك**: `usenet::start_engine/open_release/stop_engine` يشغّل `nuvio-usenet` (المحرّك الرسمي من `NuvioMedia/nuvio-usenet-engine` بنفس بروتوكول VyseTV) عبر bootstrap JSON على stdin، يقرأ المنفذ من stdout، ويفتح NZB عبر `POST /sessions` ثم يمرّر رابط `/stream/…` إلى مشغل GTK4 عبر `GtkApp::play_url` (زر «تشغيل» بجانب كل نتيجة في صفحة Usenet). المسار يُضبط بـ `NUVIO_USENET_ENGINE`.
- **المتبقي**: دمج نتائج Usenet في نافذة المصادر العامة وشارات الحالة، ودعم صيغ `repo.json`/Vega وWebCrypto.

## خطة النقل المقترحة إلى GTK4

1. **نواة Rust** (`crates/nuvio-app`): أنماط `UsenetProvider`/`UsenetIndexer`، تخزين آمن محلي،
   عميل Newznab (XML مع رفض DOCTYPE وحد 4MiB)، ترتيب/تصفية، ودمج النتائج في `StreamEntry`
   الحالي بدل مصدر موازٍ.
2. **محرّك البث**: الخيار الأدنى هو تشغيل ملف `vyse-usenet-linux-amd64` كعملية فرعية والتعامل
   مع بروتوكوله JSON، ثم تمرير `/stream/...` إلى المشغل عبر `playback` الموجود. إعادة تنفيذ
   المحرّك في Rust أكبر بكثير ولا يُنصح بها في البداية.
3. **الواجهة**: قسم «Usenet» في الإعدادات (مزوّدون/indexers + اختبار + ضبط الاتصالات)،
   شارات في نافذة المصادر، ودعم روابط/ملفات NZB في البحث.
4. **الاختبار**: Newznab/XML مع خادم وهمي، ثم تشغيل هادئ (headless) مع NZB تجريبي.

> الترخيص: `engine/LICENSE` GPL-3.0؛ أي نقل مباشر يجب أن يحافظ على `engine/licenses/`
> و`NOTICE.md` وإسناد AltMount (MIT) وnntppool/nzbparser (MIT) وrardecode (BSD).
