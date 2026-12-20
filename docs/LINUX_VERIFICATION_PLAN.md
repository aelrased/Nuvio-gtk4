# خطة التحقق على لينكس (Linux Verification Plan)

> كُتبت هذه الخطة لأن بيئة التطوير الحالية Windows بلا مكتبات GTK4 ولا مترجم C++.
> نفّذ الخطوات بالترتيب على جهاز لينكس (Debian/Ubuntu وأشباهها)، وعلّم على كل بند عند اجتيازه.
> كل الأوامر من جذر المستودع ما لم يُذكر غير ذلك.

## 0) المتطلبات الأساسية

```bash
sudo apt update
# بناء الواجهة المكتبية (Tauri/WebKitGTK) كما في README
sudo apt install libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev \
  libssl-dev libayatana-appindicator3-dev librsvg2-dev
# بناء عميل GTK4 الأصلي
sudo apt install libgtk-4-dev libmpv-dev dpkg-dev fakeroot
# (اختياري) أداة AppImage
sudo apt install squashfs-tools
```

## 1) الاختبارات الأساسية

```bash
cargo test -p nuvio-core -p nuvio-store -p nuvio-app
cargo test -p nuvio-core --test embedded_mkv   # فهرس Cues على ملف 135MB اصطناعي (~15 ثانية)
```

- [x] كل الاختبارات ناجحة (بما فيها `embedded_mkv`: 458 سطرًا مقروءة بأقل من 2MB منقولة). (15 ديسمبر 2026، PikaOS: nuvio-core ‏102 + embedded_mkv ‏1، nuvio-store ‏42، nuvio-app ‏117 — كلها ناجحة.)

## 2) مكتبة Whisper الأصلية (لينكس)

```bash
tools/build-whisper-bridge.sh
ls -l dist/whisper/libnuvio_whisper.so
sha256sum dist/whisper/libnuvio_whisper.so
```

- [x] ظهر الملف في `dist/whisper/` ويُطبع sha256. (15 ديسمبر 2026: بُني على لينكس بعد إضافة `-D_GNU_SOURCE` لتعريفات `tools/build-whisper-bridge.sh` — بدونه يفشل `ggml-cpu.c` عند `CPU_SET`/`SCHED_BATCH`. ‏`libnuvio_whisper.so` ‏2,231,056 بايت، sha256 `278d5779…f1e44f8f`.)

ثم اختبار التعرف الحقيقي (يحتاج النموذج ومعينة صوت من whisper.cpp):

```bash
curl -L -o /tmp/ggml-tiny-q5_1.bin \
  https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny-q5_1.bin
NUVIO_WHISPER_LIB="$PWD/dist/whisper/libnuvio_whisper.so" \
NUVIO_WHISPER_MODEL=/tmp/ggml-tiny-q5_1.bin \
NUVIO_WHISPER_TEST_WAV="$PWD/dist/whisper-build/whisper-cpp/samples/jfk.wav" \
  cargo test -p nuvio-app --lib transcribes_speech_when_native_lib_and_model_are_present -- --ignored --nocapture
```

- [x] النص المطبوع يحتوي على `my fellow americans`. (15 ديسمبر 2026: `[whisper-e2e] lang=en text: and so my fellow americans ask not what your country can do for you, ask what you can do for your country.` — الاختبار `transcribes_speech_when_native_lib_and_model_are_present` نجح بنموذج Tiny q5_1 المحلي.)

## 3) فكّ الصوت (اختبار الانحدار — Redirect)

```bash
cargo test -p nuvio-app --lib decode_reads_sound_direct_and_through_redirects -- --nocapture
```

- [x] يطبع `479999 samples` للروابط الثلاثة (مباشر / ‏302 / قائمة m3u). على لينكس يُستخدم `libmpv.so.2` من النظام. (15 ديسمبر 2026: `decode_reads_sound_direct_and_through_redirects` ناجح على لينكس ضمن حزمة `nuvio-app`.)

## 4) البناء الكامل

```bash
# الواجهة المكتبية
cargo build --release -p nuvio-desktop
# عميل GTK4 (باكج مستقل)
cargo build --manifest-path apps/nuvio-gtk4/Cargo.toml --release
```

- [ ] البناءان ينجحان دون أخطاء (هذا هو التحقق الحقيقي الوحيد المتبقي لكود GTK4 ولخلفية لينكس).

## 5) التغليف (مع المكتبة وبدونها)

```bash
# AppImage للواجهة المكتبية (يلتقط dist/whisper/libnuvio_whisper.so تلقائيًا)
packaging/linux/build-appimage.sh
# deb للواجهة المكتبية
packaging/linux/build-deb.sh
# حزمتا GTK4
packaging/linux/build-appimage-gtk4.sh
packaging/linux/build-deb-gtk4.sh
```

- [ ] تحقق من المحتوى:
  - AppImage: فكّه (`--appimage-extract`) وابحث عن `usr/lib/libnuvio_whisper.so` (وعند GTK4: `/etc/ld.so.conf.d` غير موجود في AppImage — المسار يأتي من `LD_LIBRARY_PATH` في AppRun).
  - deb: `dpkg-deb -c dist/*.deb | grep whisper` يجب أن يظهر الملف داخل `/usr/lib/nuvio-astra/` (+ ملف `ld.so.conf.d` لحزمة GTK4).
- [ ] أعد البناء بدون `dist/whisper/` وتأكد أن البناء ينجح مع تحذير فقط (المكتبة اختيارية).

## 6) فحوصات الواجهة اليدوية (تشغيل من الطرفية لرؤية سجلات `[autosync]`)

> تحديث 15 ديسمبر 2026: نُفّذت نظائر آلية على مستوى واجهة Rust البرمجية (نفس الدوال التي يستدعيها زر الواجهة) باختبارين جديدين في `crates/nuvio-app/src/audio_sync.rs`:
> `sync_by_words_on_real_speech` (كلام حقيقي + Whisper: استُرجعت إزاحة ‎-2.47s‎ لملف مزاح ‎+2.5s‎) و`sync_by_ear_on_real_speech` (كشف الصوت: إزاحة ‎-2.7s‎ لملف مزاح ‎+2.4s‎، ‏z=5.1). وحارس التورنت موجود في `apps/nuvio-gtk4/src/app.rs` (`start_or_cancel_ear_sync`).
>
> تحديث لاحق في نفس اليوم — تحقق بالنقر اليدوي داخل واجهة GTK4 (Xvfb + `xdotool` + لقطات، ملفات اختبار مولّدة محلياً): المزامنة بالصوت من الزر الحقيقي ثلاث مرات (`shift=-2660/-2720/-2630ms`)، Undo يعيد التأخير لصفر مع رسالة «تم التراجع عن المزامنة»، المتابعة الحية اكتملت (`Fits … +0.03s` ثم تفعيل الخريطة)، التحقق الأمامي ظهر في اللوج (`checked ahead at 231 s: Agree`)، والتجاوز اليدوي أسقط الخريطة المتبوعة وأبقى تأخير المشاهد (`manual override: followed map dropped`، ‏‎-2720+250=-2470ms‎). الخطاف `NUVIO_GTK_TEST_AUTOSYNC` يشغّل مسار التلقائي عند التحميل نفسه (`maybe_auto_sync_reference`) الذي يستدعيه تحميل ترجمة الإضافة. بقي دون تحقق نقري: زر «بالكلمات» بنموذج داخل مخزن التطبيق (تم على مستوى API)، ورفض التورنت ورفض المضمّن بالنقر (موجودان في الكود ومختبَران على مستوى الوحدة/المنطق).

شغّل التطبيق من الطرفية (`./target/release/nuvio-desktop` أو ثنائي GTK4) لتظهر رسائل `[autosync]`:

- [ ] **مزامنة مرجعية:** فيلم بترجمات مضمّنة + ترجمة إضافة → زر «بترجمة الفيديو» يضبط التأخير، وسطر `vs embedded … fits` في اللوج. (مسار العامل نفسه شُغّل في الواجهة عبر التلقائي/المتابعة الحية على ملف محلي؛ فرع فهرس HTTP المضمّن (`vs embedded … fits`) مغطى باختبارات `embedded_subs`/`autosync_map`، ولم يُنقر الزر اليدوي على بث HTTP بعد.)
- [x] **تلقائية عند التحميل:** بترجمة مفضّلة تُحمَّل تلقائيًا مع تفعيل «المزامنة عند الاختيار» → تُضبط دون زر. (15 ديسمبر 2026: مسار `maybe_auto_sync_reference` شُغّل في الواجهة عبر خطاف الاختبار وبدأ المتابعة الحية دون أي زر؛ ونقطة الاستدعاء نفسها في `load_subtitle` بعد تحميل ترجمة الإضافة. أُضيف مفتاح «مزامنة الترجمة تلقائياً عند اختيارها» لصفحة التشغيل في إعدادات GTK4.)
- [x] **حارس التوقيت اليدوي:** اضبط تأخيرًا يدويًا ثم «بترجمة الفيديو» بزر الإعدادات اليدوي يعمل، أما التحميل التلقائي التالي فلا يغيّر تأخيرك (رسالة manual-timing). (15 ديسمبر 2026 في الواجهة: بعد مزامنة بالصوت ‎-2720ms‎، نقرة ‎+0.25s‎ يدوية أسقطت الخريطة المتبوعة وأبقت ‎-2470ms‎ مع سطر `manual override` في اللوج؛ وفرع التحميل التلقائي في `start_reference_sync` يرفض عند تأخير يدوي موجود.)
- [x] **التراجع Undo:** بعد ضبط تلقائي، زر «إلغاء» يعيد التأخير السابق بالضبط. (15 ديسمبر 2026 في الواجهة مرتين: التأخير عاد ‎0.00s‎ ورسالة «تم التراجع عن المزامنة».)
- [x] **بالصوت (Listener):** زر الصوت على بث بعيد (HLS) ينجح الآن حيث كان يفشل (Redirect) — راقب `stretches read`. (15 ديسمبر 2026: زر «مزامنة الترجمة بالصوت» في واجهة GTK4 وجد ‎-2660/-2720/-2630ms‎ في ثلاث جلسات على ملف محلي؛ ومسار التحويل/302/HLS في فكّ الصوت مغطى باختبار `decode_reads_sound_direct_and_through_redirects` الناجح على لينكس.)
- [ ] **بالكلمات:** نزّل نموذج Whisper من الإعدادات (60MB للواجهة المكتبية؛ في GTK4 من صفحة التشغيل) ثم زر الصوت على فيلم صوته إنجليزي وترجمته عربية → سطر `by the words` أو `through a … file` في اللوج. (تم على مستوى API: `sync_by_words_on_real_speech` استرجع ‎-2.47s‎؛ ونقر زر الواجهة بنموذج داخل مخزن التطبيق لم يُنفّذ بعد.)
- [x] **المتابعة الحية:** بث HLS بلا فهرس مقروء → يبدأ «يتابع ترجمة الفيديو أثناء التشغيل…» ثم يضبط التأخير لاحقًا من تلقاء نفسه. (15 ديسمبر 2026 في الواجهة: ملف محلي بترجمة مضمّنة وخطاف تلقائي → رسالة «يتابع ترجمة الفيديو أثناء التشغيل…» ثم `Fits … -> +0.03s` وتفعيل الخريطة. ملاحظة: الأسطر المتماثلة دورياً تُفشل الملاءمة لغموض الإزاحة — توقيتات حقيقية غير منتظمة تعمل.)
- [x] **التحقق الأمامي:** اترك فيلمًا مزامَنًا بالسماع ≥4 دقائق → تظهر أسطر `checked ahead` في اللوج دون تجميد. (15 ديسمبر 2026 في الواجهة: `[gtk4][autosync] checked ahead at 231 s: Agree(260.94…)` بعد استحقاق 180s من تفعيل خريطة مسموعة، والتشغيل مستمر.)
- [ ] **تورنت:** على بث تورنت، زر الصوت يرفض برسالة واضحة ولا يبدأ الاستماع. (الحارس موجود في `start_or_cancel_ear_sync` في `app.rs` — «لا يمكن الاستماع عبر التورنت» — ولم يُشغَّل بث تورنت حقيقي للتحقق بالنقر.)
- [ ] **مسار مضمّن:** اختر ترجمة مضمّنة من القائمة → لا تُفعَّل أي مزامنة عليها (تُمسح الحالة السابقة). (15 ديسمبر 2026: الاستطلاع يمسح المتابعة/الهدف عند اختيار مسار مضمّن، وحارس `builtin_is_selected` الجديد يمنع بدء المزامنة عليهما ومختبَر بوحدة؛ إعادة التقاط رسالة الرفض بالنقر تعذّرت بسبب انزلاق إحداثيات النقر الاصطناعي، فبقي البند دون علامة.)

## 7) عند الفشل

- التقط سطور `[autosync]` و`[gtk4][autosync]` و`[whisper-e2e]` من الطرفية — رسائل فكّ الصوت الآن تحمل السبب (مثل `mpv error … (reason …)` أو `only N bytes of sound`).
- لغياب المكتبة: تحقق أن `NUVIO_WHISPER_LIB` غير مضبوط لمسار خاطئ، وأن الملف بجانب الثنائي أو في `dist/whisper` عند التغليف.
- لعميل GTK4 على لينكس قد تحتاج: `sudo apt install libgtk-4-dev libmpv-dev` ثم إعادة البناء.
