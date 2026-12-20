# مراجعة نظام Plugins في VyseTV (GitLab) ومقارنته بنقل Nuvio

**المصدر:** https://gitlab.com/ayman707-ux/vysetv — رأس `main` (`99725e1`, 28 نوفمبر 2026).
الملفات: `lib/data/sources/plugins/{README.md,js_plugins.dart,plugin_index.dart,plugin_catalogs.dart,web_crypto.dart}`،
`assets/plugins/{helpers.js,scraper_runtime.js,vega_runtime.js}`، ومثال `example/{repo.json,demo.js}`.

## 1. كيف يعمل VyseTV

- **وحدة التثبيت هي «مستودع»** يُضاف كأنه Stremio addon من الإعدادات ← Addons ← لصق الرابط.
  المستودع يصبح addon واحداً يُمكن نقله/تعطيله/حذفه؛ السكربتات نفسها لا تُزامن مع الحساب،
  كل جهاز ينزّلها عند أول استخدام، ويُعاد فحصها يومياً؛ فقط السكربتات التي تغيّر `version`
  تُنزَّل مجدداً.
- **ثلاثة صيغ للمستودع** (كلها تُعامل كـ addon واحد):
  1. `repo.json` الخاص بـ VyseTV: `{"name","plugins":[{"id","name","version","note","types","url"}]}`،
     عقد السكربت `getStreams(query)` مع كائن استعلام غني (tmdb/imdb/العنوان/السنة/الموسم/الحلقة،
     كل الأسماء المعروفة، علم أنيمي) ونتائج `[{url,type,quality,server,label,audio,headers}]`.
  2. `manifest.json` لقوائم السكريبر Community (حقل `scrapers`، CommonJS، `getStreams(tmdbId,type,season,episode)`)
     عبر `scraper_runtime.js` (fetch/cheerio/axios/crypto-js حقيقية).
  3. `manifest.json` لمزوّدي Vega (ملفات posts/meta/stream/episodes).
- **المحرك**: QuickJS عبر `flutter_js` على most المنصات وJavaScriptCore على Apple؛ كل استدعاء في
  `Isolate` منفصل وبيئة جديدة تماماً. حدود: 20s CPU (25s إجمالي)، 96MB ذاكرة حيث يدعم المحرك ذلك،
  5–8 سكربتات متوازية حسب عدد الأنوية، ونتائج تُعرض فور ورودها.
- **البيئة/العزل**: لا DOM ولا `fetch` ولا `require` ولا WASM؛ فقط `http()` (يمنع:
  يمنع localhost والخواص/CGNAT/link-local/`*.local` حتى بعد إعادة التوجيه، 5 redirects،
  timeout حتى 20s، لا يرمي استثناءً بل `status:0`)، `crypto.subtle` عبر جسر Dart،
  مساعدات مطابقة العناوين (`searchBest`, `bestMatch`, …)، `parseHtml`، و`console.log` يُكتب في
  *Plugin log*.
- **«Find plugins»**: فهرس عام يبنيه خادم VyseTV يومياً (يبحث في مواقع الكود ويقرأ البيانات)،
  يُنزَّل مرة ويُحفظ محلياً؛ يسمح بالتصفية حسب النوع/اللغة/المميز/ adult ويضيف المستودع بنقرة.
- **كتالوجات من السكربتات**: `plugin_catalogs.dart` تعرض ما تجده السكربتات ككتالوجات Stremio
  (`pl:<repo-key>:<plugin>:<id>`) في الرئيسية/البحث/التفاصيل، مع صفحات/genre/search.
- **الحفلات**: رابط المضيف لا يُشارك؛ يُرسل للضيوف معرّف السكربت وترتيب النتيجة، فيعيد كل ضيف
  تشغيل سكربته محلياً (بلا تثبيت) ويختار أقرب رابط.

## 2. ما لدينا في NuvioAstragtk4

| البند | الحالة |
|---|---|
| محرك `nuvio-plugins` | QuickJS (`rquickjs`)، بيئة جديدة لكل استدعاء؛ 96MB ذاكرة، 25s CPU، 60s إجمالي، 10 متوازية |
| حظر الشبكة الخاصة | ✅ أقوى: يمنع loopback/private/CGNAT/link-local/`*.local|internal` **ويعيد التحقق من IP بعد DNS** (DoH-aware) |
| جسر المضيف | `fetch` مُقيَّد، DOM عبر محددات CSS، `crypto-js` و`crypto`، `console.log`، `setTimeout` |
| صيغة المستودع | `manifest.json` بنظام Nuvio الأصلي فقط (`name`, `version`, `scrapers[]`)، تحقق من الكود عند التثبيت، تحديث حسب `version` |
| البث | `search_streamed` يمرّر نتائج كل سكريبت فور ورودها ويُحوّلها إلى `StreamItem` عادية (نفس المشغل/الهيدر/relay) |
| واجهة GTK4 | ⚠️ عرض + تفعيل عام فقط؛ لا إضافة/تحديث/حذف مستودع، ولا تفعيل سكريبت فردي |
| سجل السكربت | `PluginOutput.log` يُجمَع في المحرك لكن `services::plugins::search_streamed` يتجاهله |
| فهرس/كتالوجات/WebCrypto/حفلات | ❌ غير موجودة |

## 3. الفجوات القابلة للإصلاح (مرتّبة)

1. ✅ **أُنجزت واجهة GTK4**: `nuvio-app::services::plugins::Manager` يوفر بالفعل
   `add/refresh/remove/set_enabled/set_scraper_enabled`. يكفي بناء صفحة تشبه `PluginsManager.tsx`
   الأصلية: حقل رابط + «إضافة»، بطاقة لكل مستودع (اسم/إصدار/عدد سكريبتات/تاريخ) مع
   «تحديث» و«حذف»، ومفتاح لكل سكريبت، وحالة/رسالة واضحة. هذا يغلق الفجوة المسجّلة في
   `FULL_COMPARISON.md` (`plugins: ⚠️`).
2. ✅ **أُنجز إظهار سجل السكربت**: `search_streamed` يخزّن `run.log` في `Manager::logs()`، وتعرضه
   في صفحة Plugins (كما «Plugin log» في VyseTV) — مفيد لتشخيص السكريبتات الفاشلة.
3. **قبول صيغة `repo.json` أيضاً** (`plugins[]` بدل `scrapers[]`) في `nuvio-plugins::manifest`:
   جسر بسيط يحول كل `plugin` إلى `PluginScraper` بعقد `getStreams(query)`؛ يوسّع مصادر السكربتات
   دون تغيير المحرك.
4. **WebCrypto (`crypto.subtle`)**: VyseTV يوفّره عبر Dart؛ لدينا `crypto-js` فقط. إضافة جسر
   AES-GCM/SHA/HMAC/PBKDF2 في `host.rs` تُفيد السكريبتات الحديثة (اختياري).
5. **فهرس «Find plugins»** و**كتالوجات السكربتات** و**دعم الحفلات**: مشاريع أكبر، مؤجّلة.

## 4. ملاحظات أمنية

- كلا المشروعين يمنعان الوصول إلى شبكة الجهاز؛ حظر Nuvio بعد حلّ DNS أقوى، لكن VyseTV يمنع
  أيضاً `*.local` بعد كل redirect — يُستحسن إضافة فحص `*.internal` (موجود لدينا) وتأكيد أن
  كل redirect يعيد `validate_target` (يبدو كذلك في `host.rs`).
- لا تُخزَّن مفاتيح/كلمات مرور السكريبتات في الحساب في أيّ من المشروعين.

## الخلاصة

النواة عندنا مكافئة أو أقوى أمنياً؛ الفجوة العملية هي **الواجهة** ثم **سجل السكربت**.
نُفِّذ البندان 1 و2 وبُني المشروع نهائياً؛ المتبقى من هذه المراجعة هو البند 3 فما بعده.
