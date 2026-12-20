//! Settings → Collections: visual editor for collections, folders and addon-catalog sources.
//! Mirrors the original's `collections_edit` / `collections_save` commands: the stored JSON is
//! edited through `nuvio-app::services::collections`, so unknown fields and TMDB/Trakt sources
//! survive a save.

use crate::gtk_ui::i18n::t;
use crate::gtk_ui::util::run_blocking;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, DropDown, Entry, Label, Orientation, Switch, TextView,
};
use nuvio_app::services::collections;
use nuvio_app::AppCore;
use nuvio_core::manifest::AddonManifest;
use serde_json::Value;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

struct EditorState {
    core: Arc<AppCore>,
    stored: RefCell<Value>,
    edits: RefCell<Vec<collections::EditCollection>>,
    catalogs: RefCell<Vec<collections::CatalogOption>>,
    manifests: RefCell<Vec<AddonManifest>>,
}

fn new_id(prefix: &str) -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    format!("{prefix}_{millis:x}")
}

fn muted(text: &str) -> Label {
    let label = Label::new(Some(text));
    label.add_css_class("muted");
    label.set_wrap(true);
    label.set_max_width_chars(90);
    label.set_xalign(crate::gtk_ui::i18n::start_align());
    label.set_halign(Align::Fill);
    label
}

fn row(name: &str, control: &impl IsA<gtk4::Widget>) -> GtkBox {
    let row = GtkBox::new(Orientation::Horizontal, 10);
    row.set_direction(crate::gtk_ui::i18n::text_direction());
    let label = Label::new(Some(name));
    label.set_xalign(crate::gtk_ui::i18n::start_align());
    label.set_halign(Align::Fill);
    label.set_hexpand(true);
    row.append(&label);
    row.append(control);
    row
}

fn persist(state: &EditorState, edits: &[collections::EditCollection]) -> Result<Value, String> {
    let profile = state.core.active_profile();
    let stored = state.stored.borrow().clone();
    let next = collections::apply(&stored, edits);
    collections::validate_edited(&next)?;
    state
        .core
        .app_store
        .set_collections(profile, &next)
        .map_err(|error| error.to_string())?;
    *state.stored.borrow_mut() = next.clone();
    Ok(next)
}

/// Builds the Collections page body in Settings.
pub fn build(core: Arc<AppCore>, body: GtkBox) {
    let state = Rc::new(EditorState {
        core,
        stored: RefCell::new(Value::Array(Vec::new())),
        edits: RefCell::new(Vec::new()),
        catalogs: RefCell::new(Vec::new()),
        manifests: RefCell::new(Vec::new()),
    });

    let page = GtkBox::new(Orientation::Vertical, 12);
    page.set_direction(crate::gtk_ui::i18n::text_direction());
    let list_pane = GtkBox::new(Orientation::Vertical, 10);
    list_pane.set_direction(crate::gtk_ui::i18n::text_direction());
    let editor_pane = GtkBox::new(Orientation::Vertical, 10);
    editor_pane.set_direction(crate::gtk_ui::i18n::text_direction());
    editor_pane.set_visible(false);
    page.append(&list_pane);
    page.append(&editor_pane);
    body.append(&page);

    let status = muted("");
    let search = Entry::new();
    search.set_placeholder_text(Some(&t("ابحث عن مجموعة…")));
    let new_button = Button::with_label(&t("+ مجموعة جديدة"));
    new_button.add_css_class("primary");
    let list = GtkBox::new(Orientation::Vertical, 6);
    list.set_direction(crate::gtk_ui::i18n::text_direction());
    let advanced_button = Button::with_label(&t("متقدم (JSON)"));
    advanced_button.add_css_class("secondary");
    let advanced = GtkBox::new(Orientation::Vertical, 8);
    advanced.set_direction(crate::gtk_ui::i18n::text_direction());
    advanced.set_visible(false);
    let json = TextView::new();
    json.set_monospace(true);
    json.set_vexpand(true);
    json.set_height_request(crate::gtk_ui::px(220));
    let json_save = Button::with_label(&t("حفظ JSON"));
    json_save.add_css_class("secondary");
    advanced.append(&json);
    advanced.append(&json_save);
    list_pane.append(&search);
    list_pane.append(&new_button);
    list_pane.append(&status);
    list_pane.append(&list);
    list_pane.append(&advanced_button);
    list_pane.append(&advanced);

    // `render_list` is stored so callbacks (delete/save) can refresh it after writing.
    let render_slot: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let render_list: Rc<dyn Fn()> = {
        let state = state.clone();
        let list = list.clone();
        let search = search.clone();
        let status_label = status.clone();
        let editor_pane = editor_pane.clone();
        let list_pane = list_pane.clone();
        let slot = render_slot.clone();
        Rc::new(move || {
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            let state = state.clone();
            let list = list.clone();
            let search = search.clone();
            let status_label = status_label.clone();
            let editor_pane = editor_pane.clone();
            let list_pane = list_pane.clone();
            let slot = slot.clone();
            let query = search.text().trim().to_ascii_lowercase();
            let edits = state.edits.borrow().clone();
            if edits.is_empty() {
                list.append(&muted(&t("لا توجد مجموعات. أنشئ مجموعة أولاً.")));
            }
            for (index, collection) in edits.iter().enumerate() {
                if !query.is_empty() && !collection.title.to_ascii_lowercase().contains(&query) {
                    continue;
                }
                let card = GtkBox::new(Orientation::Horizontal, 10);
                card.set_direction(crate::gtk_ui::i18n::text_direction());
                card.add_css_class("episode-row");
                let sources: usize = collection.folders.iter().map(|f| f.sources.len() + f.other_sources).sum();
                let title = Label::new(Some(&crate::gtk_ui::i18n::t_fmt("{} — {} مجلدات · {} مصادر", &[format!("{}", collection.title), format!("{}", collection.folders.len()), format!("{}", sources)])));
                title.set_xalign(crate::gtk_ui::i18n::start_align());
                title.set_halign(Align::Fill);
                title.set_hexpand(true);
                title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                card.append(&title);

                let delete = Button::with_label(&t("حذف"));
                delete.add_css_class("secondary");
                {
                    let state = state.clone();
                    let delete_slot = slot.clone();
                    let status_label = status_label.clone();
                    let id = collection.id.clone();
                    delete.connect_clicked(move |button| {
                        // Two-step confirmation without a modal dialog.
                        if button.label().as_deref() != Some(t("تأكيد؟").as_str()) {
                            button.set_label(&t("تأكيد؟"));
                            return;
                        }
                        let mut next = state.edits.borrow().clone();
                        next.retain(|c| c.id != id);
                        match persist(&state, &next) {
                            Ok(_) => {
                                *state.edits.borrow_mut() = next;
                                status_label.set_text(&t("تم حذف المجموعة."));
                                if let Some(render) = delete_slot.borrow().as_ref() {
                                    (render.as_ref())();
                                }
                            }
                            Err(error) => status_label.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر الحذف: {}", &[format!("{}", error)])),
                        }
                    });
                }
                card.append(&delete);

                let edit = Button::with_label(&t("تعديل"));
                edit.add_css_class("primary");
                {
                    let state = state.clone();
                    let index = index;
                    let editor_pane = editor_pane.clone();
                    let list_pane = list_pane.clone();
                    let status_label = status_label.clone();
                    let edit_slot = slot.clone();
                    edit.connect_clicked(move |_| {
                        let render = edit_slot.borrow().as_ref().map(|callback| callback.clone());
                        let Some(render) = render else { return };
                        open_editor(
                            &state,
                            index,
                            &editor_pane,
                            &list_pane,
                            &status_label,
                            &render,
                            false,
                        );
                    });
                }
                card.append(&edit);
                list.append(&card);
            }
        })
    };
    *render_slot.borrow_mut() = Some(render_list.clone());

    {
        let render = render_list.clone();
        search.connect_changed(move |_| {
            (render.as_ref())();
        });
    }
    {
        let state = state.clone();
        let editor_pane = editor_pane.clone();
        let list_pane = list_pane.clone();
        let status_label = status.clone();
        let render = render_list.clone();
        new_button.connect_clicked(move |_| {
            let draft = collections::EditCollection {
                id: new_id("col"),
                title: t("مجموعة جديدة"),
                backdrop: None,
                view_mode: "TABBED_GRID".into(),
                show_all_tab: true,
                pin_to_top: false,
                folders: Vec::new(),
            };
            state.edits.borrow_mut().push(draft);
            let index = state.edits.borrow().len() - 1;
            open_editor(
                &state,
                index,
                &editor_pane,
                &list_pane,
                &status_label,
                &render,
                true,
            );
            (render.as_ref())();
        });
    }
    {
        let state = state.clone();
        let json = json.clone();
        advanced_button.connect_clicked(move |button| {
            let visible = !advanced.get_visible();
            advanced.set_visible(visible);
            button.set_label(&(if visible { t("إخفاء JSON") } else { t("متقدم (JSON)") }));
            if visible {
                let edits = state.edits.borrow().clone();
                let stored = state.stored.borrow().clone();
                let value = collections::apply(&stored, &edits);
                json.buffer().set_text(
                    &serde_json::to_string_pretty(&value).unwrap_or_else(|_| "[]".into()),
                );
            }
        });
    }
    {
        let state = state.clone();
        let json = json.clone();
        let status_label = status.clone();
        let render = render_list.clone();
        json_save.connect_clicked(move |_| {
            let buffer = json.buffer();
            let text = buffer
                .text(&buffer.start_iter(), &buffer.end_iter(), false)
                .to_string();
            let value: Value = match serde_json::from_str(&text) {
                Ok(value) => value,
                Err(error) => {
                    status_label.set_text(&crate::gtk_ui::i18n::t_fmt("JSON غير صالح: {}", &[format!("{}", error)]));
                    return;
                }
            };
            if let Err(error) = collections::validate_edited(&value) {
                status_label.set_text(&crate::gtk_ui::i18n::t_fmt("المستند غير صالح: {}", &[format!("{}", error)]));
                return;
            }
            let profile = state.core.active_profile();
            if let Err(error) = state.core.app_store.set_collections(profile, &value) {
                status_label.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر الحفظ: {}", &[format!("{}", error)]));
                return;
            }
            *state.stored.borrow_mut() = value.clone();
            let manifests = state.manifests.borrow().clone();
            *state.edits.borrow_mut() = collections::editable(&value, &manifests);
            status_label.set_text(&t("✓ تم حفظ JSON."));
            (render.as_ref())();
        });
    }

    // Load stored collections + installed addon catalogs off the GTK thread.
    let status_label = status.clone();
    let render = render_list.clone();
    run_blocking(
        "nuvio-collections-load",
        {
            let core = state.core.clone();
            move || {
                core.runtime.block_on(async {
                    let loaded = core.addons.loaded().await?;
                    let stored = collections::stored(&core.app_store, loaded.profile);
                    let edits = collections::editable(&stored, &loaded.manifests);
                    let catalogs = collections::catalog_options(&loaded.manifests);
                    Ok::<_, String>((stored, edits, catalogs, loaded.manifests.clone()))
                })
            }
        },
        move |result| match result {
            Ok((stored, edits, catalogs, manifests)) => {
                *state.stored.borrow_mut() = stored;
                *state.edits.borrow_mut() = edits;
                *state.catalogs.borrow_mut() = catalogs;
                *state.manifests.borrow_mut() = manifests;
                status_label.set_text("");
                (render.as_ref())();
            }
            Err(error) => status_label.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر تحميل المجموعات: {}", &[format!("{}", error)])),
        },
    );
}

fn open_editor(
    state: &Rc<EditorState>,
    index: usize,
    editor_pane: &GtkBox,
    list_pane: &GtkBox,
    status: &Label,
    render_list: &Rc<dyn Fn()>,
    is_new: bool,
) {
    while let Some(child) = editor_pane.first_child() {
        editor_pane.remove(&child);
    }
    let draft = state.edits.borrow().get(index).cloned();
    let Some(draft) = draft else { return };

    let title = Label::new(Some(&crate::gtk_ui::i18n::t_fmt("تعديل: {}", &[format!("{}", draft.title)])));
    title.add_css_class("settings-subhead");
    title.set_xalign(crate::gtk_ui::i18n::start_align());
    title.set_halign(Align::Fill);
    editor_pane.append(&title);

    let name = Entry::new();
    name.set_text(&draft.title);
    editor_pane.append(&row(&t("العنوان"), &name));
    let backdrop = Entry::new();
    backdrop.set_placeholder_text(Some("https://…/backdrop.jpg"));
    backdrop.set_text(draft.backdrop.as_deref().unwrap_or(""));
    editor_pane.append(&row(&t("صورة الخلفية"), &backdrop));

    let modes = ["TABBED_GRID", "ROWS"];
    let mode = DropDown::from_strings(&modes);
    mode.set_selected(if draft.view_mode == "ROWS" { 1 } else { 0 });
    editor_pane.append(&row(&t("طريقة العرض"), &mode));

    let pin = Switch::new();
    pin.set_active(draft.pin_to_top);
    editor_pane.append(&row(&t("تثبيت في الأعلى"), &pin));
    let show_all = Switch::new();
    show_all.set_active(draft.show_all_tab);
    editor_pane.append(&row(&t("إظهار تبويب «الكل»"), &show_all));

    editor_pane.append(&muted(&t("المجلدات والمصادر تُحفظ بعد الضغط على «حفظ المجموعة»."),
    ));
    let folders = GtkBox::new(Orientation::Vertical, 10);
    folders.set_direction(crate::gtk_ui::i18n::text_direction());
    editor_pane.append(&folders);

    // Draft is kept as data; widget edits write straight back into it.
    let draft: Rc<RefCell<collections::EditCollection>> = Rc::new(RefCell::new(draft));
    {
        let draft = draft.clone();
        name.connect_changed(move |entry| {
            draft.borrow_mut().title = entry.text().to_string();
        });
    }
    {
        let draft = draft.clone();
        backdrop.connect_changed(move |entry| {
            draft.borrow_mut().backdrop = Some(entry.text().trim().to_string()).filter(|s| !s.is_empty());
        });
    }
    {
        let draft = draft.clone();
        mode.connect_selected_notify(move |drop| {
            draft.borrow_mut().view_mode = modes[drop.selected() as usize].to_string();
        });
    }
    {
        let draft = draft.clone();
        pin.connect_state_set(move |_, active| {
            draft.borrow_mut().pin_to_top = active;
            glib::Propagation::Proceed
        });
    }
    {
        let draft = draft.clone();
        show_all.connect_state_set(move |_, active| {
            draft.borrow_mut().show_all_tab = active;
            glib::Propagation::Proceed
        });
    }

    let render_folders_slot: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let render_folders: Rc<dyn Fn()> = {
        let state = state.clone();
        let draft = draft.clone();
        let folders = folders.clone();
        let slot = render_folders_slot.clone();
        Rc::new(move || {
            while let Some(child) = folders.first_child() {
                folders.remove(&child);
            }
            let state = state.clone();
            let draft = draft.clone();
            let folders = folders.clone();
            let slot = slot.clone();
            for (index, folder) in draft.borrow().folders.clone().into_iter().enumerate() {
                let card = GtkBox::new(Orientation::Vertical, 8);
                card.set_direction(crate::gtk_ui::i18n::text_direction());
                card.add_css_class("episode-row");

                let title_row = GtkBox::new(Orientation::Horizontal, 8);
                title_row.set_direction(crate::gtk_ui::i18n::text_direction());
                let title = Entry::new();
                title.set_text(&folder.title);
                title.set_hexpand(true);
                {
                    let draft = draft.clone();
                    title.connect_changed(move |entry| {
                        draft.borrow_mut().folders[index].title = entry.text().to_string();
                    });
                }
                let remove = Button::with_label(&t("حذف المجلد"));
                remove.add_css_class("secondary");
                {
                    let draft = draft.clone();
                    let slot = slot.clone();
                    remove.connect_clicked(move |_| {
                        draft.borrow_mut().folders.remove(index);
                        if let Some(render) = slot.borrow().as_ref() {
                            (render.as_ref())();
                        }
                    });
                }
                title_row.append(&remove);
                title_row.append(&title);
                card.append(&title_row);

                let cover = Entry::new();
                cover.set_placeholder_text(Some(&t("رابط الغلاف")));
                cover.set_text(folder.cover_image.as_deref().unwrap_or(""));
                {
                    let draft = draft.clone();
                    cover.connect_changed(move |entry| {
                        draft.borrow_mut().folders[index].cover_image =
                            Some(entry.text().trim().to_string()).filter(|s| !s.is_empty());
                    });
                }
                card.append(&row(&t("غلاف المجلد"), &cover));
                let emoji = Entry::new();
                emoji.set_placeholder_text(Some("🎬"));
                emoji.set_text(folder.cover_emoji.as_deref().unwrap_or(""));
                {
                    let draft = draft.clone();
                    emoji.connect_changed(move |entry| {
                        draft.borrow_mut().folders[index].cover_emoji =
                            Some(entry.text().trim().to_string()).filter(|s| !s.is_empty());
                    });
                }
                card.append(&row(&t("رمز المجلد"), &emoji));

                let shapes = ["poster", "landscape", "square"];
                let shape = DropDown::from_strings(&shapes);
                shape.set_selected(
                    shapes
                        .iter()
                        .position(|value| *value == folder.tile_shape)
                        .unwrap_or(0) as u32,
                );
                {
                    let draft = draft.clone();
                    shape.connect_selected_notify(move |drop| {
                        draft.borrow_mut().folders[index].tile_shape =
                            shapes[drop.selected() as usize].to_string();
                    });
                }
                card.append(&row(&t("شكل البطاقة"), &shape));

                let hide = Switch::new();
                hide.set_active(folder.hide_title);
                {
                    let draft = draft.clone();
                    hide.connect_state_set(move |_, active| {
                        draft.borrow_mut().folders[index].hide_title = active;
                        glib::Propagation::Proceed
                    });
                }
                card.append(&row(&t("إخفاء العنوان"), &hide));

                let sources_box = GtkBox::new(Orientation::Vertical, 4);
                sources_box.set_direction(crate::gtk_ui::i18n::text_direction());
                for (source_index, source) in folder.sources.iter().enumerate() {
                    let source_row = GtkBox::new(Orientation::Horizontal, 8);
                    source_row.set_direction(crate::gtk_ui::i18n::text_direction());
                    let label = Label::new(Some(&format!(
                        "{} · {}{}",
                        source.label,
                        source.content_type,
                        source
                            .genre
                            .as_ref()
                            .map(|genre| format!(" · {genre}"))
                            .unwrap_or_default()
                    )));
                    label.set_xalign(crate::gtk_ui::i18n::start_align());
                    label.set_halign(Align::Fill);
                    label.set_hexpand(true);
                    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                    let remove_source = Button::with_label(&t("إزالة"));
                    remove_source.add_css_class("secondary");
                    {
                        let draft = draft.clone();
                        let slot = slot.clone();
                        remove_source.connect_clicked(move |_| {
                            draft.borrow_mut().folders[index].sources.remove(source_index);
                            if let Some(render) = slot.borrow().as_ref() {
                                (render.as_ref())();
                            }
                        });
                    }
                    source_row.append(&remove_source);
                    source_row.append(&label);
                    sources_box.append(&source_row);
                }
                if folder.sources.is_empty() {
                    sources_box.append(&muted(&t("لا مصادر بعد.")));
                }
                card.append(&sources_box);

                // Source picker: catalog of an installed addon + optional genre.
                let catalogs = state.catalogs.borrow().clone();
                let mut names = vec![t("— اختر كتالوجاً —")];
                let mut indices: Vec<Option<usize>> = vec![None];
                for (i, option) in catalogs.iter().enumerate() {
                    names.push(option.label.clone());
                    indices.push(Some(i));
                }
                let picker = DropDown::from_strings(&names.iter().map(String::as_str).collect::<Vec<_>>());
                let genre = Entry::new();
                genre.set_placeholder_text(Some(&t("نوع (اختياري)")));
                let add = Button::with_label(&t("+ مصدر"));
                add.add_css_class("secondary");
                {
                    let draft = draft.clone();
                    let slot = slot.clone();
                    let catalogs = catalogs.clone();
                    let picker = picker.clone();
                    let genre = genre.clone();
                    add.connect_clicked(move |_| {
                        let Some(catalog_index) = indices[picker.selected() as usize] else {
                            return;
                        };
                        let option = &catalogs[catalog_index];
                        let selected_genre = genre.text().trim().to_string();
                        let option_genre = option
                            .genres
                            .iter()
                            .find(|candidate| candidate.eq_ignore_ascii_case(&selected_genre))
                            .cloned()
                            .or_else(|| (!selected_genre.is_empty()).then_some(selected_genre));
                        draft.borrow_mut().folders[index].sources.push(collections::EditSource {
                            addon_id: option.addon_id.clone(),
                            content_type: option.content_type.clone(),
                            catalog_id: option.catalog_id.clone(),
                            genre: option_genre,
                            label: option.label.clone(),
                        });
                        if let Some(render) = slot.borrow().as_ref() {
                            (render.as_ref())();
                        }
                    });
                }
                let picker_row = GtkBox::new(Orientation::Horizontal, 8);
                picker_row.set_direction(crate::gtk_ui::i18n::text_direction());
                picker_row.append(&add);
                picker_row.append(&genre);
                picker_row.append(&picker);
                card.append(&picker_row);
                folders.append(&card);
            }
            if draft.borrow().folders.is_empty() {
                folders.append(&muted(&t("لا مجلدات بعد.")));
            }
        })
    };
    *render_folders_slot.borrow_mut() = Some(render_folders.clone());

    let add_folder = Button::with_label(&t("+ مجلد جديد"));
    add_folder.add_css_class("secondary");
    {
        let draft = draft.clone();
        let render = render_folders.clone();
        add_folder.connect_clicked(move |_| {
            draft.borrow_mut().folders.push(collections::EditFolder {
                id: new_id("fld"),
                title: t("مجلد جديد"),
                cover_image: None,
                cover_emoji: None,
                tile_shape: "poster".into(),
                hide_title: false,
                sources: Vec::new(),
                other_sources: 0,
            });
            (render.as_ref())();
        });
    }
    editor_pane.append(&add_folder);

    let local_status = muted("");
    editor_pane.append(&local_status);

    let actions = GtkBox::new(Orientation::Horizontal, 8);
    actions.set_direction(crate::gtk_ui::i18n::text_direction());
    let save = Button::with_label(&t("حفظ المجموعة"));
    save.add_css_class("primary");
    let cancel = Button::with_label(&t("إلغاء"));
    cancel.add_css_class("secondary");
    {
        let state = state.clone();
        let draft = draft.clone();
        let status = status.clone();
        let local_status = local_status.clone();
        let editor_pane = editor_pane.clone();
        let list_pane = list_pane.clone();
        let render_list = render_list.clone();
        save.connect_clicked(move |_| {
            let collection = draft.borrow().clone();
            let mut edits = state.edits.borrow().clone();
            if let Some(current) = edits.iter_mut().find(|c| c.id == collection.id) {
                *current = collection;
            } else {
                edits.push(collection);
            }
            match persist(&state, &edits) {
                Ok(_) => {
                    *state.edits.borrow_mut() = edits;
                    status.set_text(&t("✓ تم حفظ المجموعة."));
                    editor_pane.set_visible(false);
                    list_pane.set_visible(true);
                    (render_list.as_ref())();
                }
                Err(error) => {
                    let message = crate::gtk_ui::i18n::t_fmt("تعذّر الحفظ: {}", &[format!("{}", error)]);
                    status.set_text(&message);
                    local_status.set_text(&message);
                }
            }
        });
    }
    {
        let state = state.clone();
        let editor_pane = editor_pane.clone();
        let list_pane = list_pane.clone();
        let render_list = render_list.clone();
        let draft_id = draft.borrow().id.clone();
        cancel.connect_clicked(move |_| {
            if is_new {
                let mut edits = state.edits.borrow_mut();
                edits.retain(|collection| collection.id != draft_id);
            }
            editor_pane.set_visible(false);
            list_pane.set_visible(true);
            (render_list.as_ref())();
        });
    }
    actions.append(&cancel);
    actions.append(&save);
    editor_pane.append(&actions);

    editor_pane.set_visible(true);
    list_pane.set_visible(false);
    (render_folders.as_ref())();
}
