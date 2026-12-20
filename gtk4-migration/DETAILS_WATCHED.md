# علامة المشاهدة وأقسام التفاصيل القابلة للضبط — اكتملت (29 نوفمبر 2026)

## علامة المشاهدة

- شاشة التفاصيل تعرض شارة «✓ تمت المشاهدة» بجانب العنوان، وزر «○ علامة مشاهدة / ✓ تمت المشاهدة»
  في أزرار البطل يبدّل العلامة عبر `AppStore::toggle_watched` (يُزامَن مع الحساب تلقائياً).
- كل حلقة في قائمة المواسم لها زر «✓/○» مستقل؛ الحلقة المشاهَدة تُظلَّل بنمط `.episode-play.watched`.
- الحالة تُقرأ من `AppStore::watched` بمفتاح `watched_key(content_type, id, season, episode)`،
  فتطابق ما تستخدمه المكتبة وسجل المشاهدة.

## أقسام التفاصيل القابلة للضبط

- `details.rs` يبني الأقسام من `ProfileSettings.meta_screen.sections` مرتّبة حسب `order`
  ومُصفّاة حسب `enabled`. الأقسام المعروضة:
  `actions` (أزرار البطل)، `overview`، `cast`، `details` (معلومات إضافية + دليل الوالدين)،
  `production` (شركات الإنتاج والشبكات)، `trailers`، `episodes`، `moreLikeThis`.
- أقسام `comments` و`collection` محفوظة للتكافؤ مع الحساب ولا تعرض شيئاً بعد.
- تُطبَّق أيضاً: `show_overall_ratings`، `background_mode` (عادي/سينمائي/لون مسيطر)،
  `episode_card_style`، `episode_ratings_visibility`.

## صفحة الإعدادات «التفاصيل»

- مفاتيح تفعيل لكل قسم + أسهم ↑↓ لتغيير الترتيب (يُحفظ `order` فوراً).
- خيارات الخلفية، شكل بطاقة الحلقة، ظهور التقييمات، تعتيق غير المشاهَد، تعليقات Trakt،
  وانتقال البوستر المتحرك.

## الملفات

`gtk_ui/screens/details.rs`، `gtk_ui/screens/details_settings.rs` (جديد)،
`gtk_ui/screens/settings.rs`، `gtk_ui/style.css`.

## التحقق

`cargo check` ✅ · `cargo build --release` ✅ · `ldd … | grep -E 'gtk-3|webkit2gtk'` → OK ·
`cargo test -p nuvio-app --lib` → 97 passed.
