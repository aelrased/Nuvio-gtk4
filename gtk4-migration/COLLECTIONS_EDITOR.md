# محرر المجموعات — اكتمل (29 نوفمبر 2026)

نُقل محرر المجموعات من التطبيق الأصلي (`apps/nuvio-desktop/src/api.rs`: `collections_edit` /
`collections_save`، و`web/src/components/CollectionsManager.tsx`) إلى GTK4.

## الملفات

| الملف | الدور |
|---|---|
| `apps/nuvio-gtk4/src/gtk_ui/screens/collections_editor.rs` | واجهة المحرر |
| `apps/nuvio-gtk4/src/gtk_ui/screens/settings.rs` | قسم «المجموعات» في الإعدادات |
| `crates/nuvio-app/src/services/collections.rs` | `editable` / `apply` / `validate_edited` / `catalog_options` (كانت موجودة بالفعل) |

## الوظائف

- **قائمة المجموعات**: بحث، إنشاء مجموعة جديدة، تعديل، وحذف (بضغطة تأكيد ثانية).
- **تعديل المجموعة**: العنوان، صورة الخلفية، طريقة العرض (`TABBED_GRID` / `ROWS`)،
  التثبيت في الأعلى، إظهار تبويب «الكل».
- **المجلدات**: إضافة/تعديل/حذف؛ العنوان، رابط الغلاف، الرمز، شكل البطاقة، إخفاء العنوان.
- **المصادر**: إضافة من كتالوجات الإضافات المثبتة مع نوع اختياري، وإزالة مصدر.
- **متقدم (JSON)**: عرض المستند وتعديله مباشرة مع تحقّق `validate_edited` قبل الحفظ.
- **الحفظ**: `collections::apply` يبقي الحقول غير المعروفة ومصادر TMDB/Trakt كما هي، ثم
  `AppStore::set_collections(profile, value)`.

## التحقق

```bash
cd apps/nuvio-gtk4 && cargo build --release
ldd target/release/nuvio-gtk4 | grep -E 'gtk-3|webkit2gtk' && echo FAIL || echo OK
cd ../.. && cargo test -p nuvio-app --lib   # يغطي apply/validate/catalog resolution
```

تحقق يدوي: الإعدادات ← المجموعات ← «+ مجموعة جديدة» ← أضف مجلداً ← أضف مصدراً من قائمة
الكتالوجات ← «حفظ المجموعة». ثم جرّب التعديل، الحذف، وتبويب «متقدم (JSON)».
