# المرحلة الرابعة (المحدّثة): البث المباشر وقوائم M3U، الإعدادات المتكاملة (`Addons`, `Plugins`, `Simkl`, `Collections`, `Discord`)، والتغليف النهائي

هذا المستند موجه لأداة **OpenCode** لتنفيذ المرحلة الرابعة والأخيرة من واجهة **GTK4 الأصلية (Native)** في `apps/nuvio-desktop`، وربط كافة الوحدات الجديدة المضافة في المستودع (`playlists.rs`, `services/m3u.rs`, `simkl.rs`, `services/simkl.rs`, `services/collections.rs`, `discord.rs`, `services/plugins.rs`, `services/debrid.rs`).

---

## الأهداف الهندسية للمرحلة 4
1. **شاشة البث المباشر وقوائم M3U (`screens/livetv.rs`):** تخطيط ثلاثي الأعمدة (التصنيفات | القنوات | معاينة الفيديو ودليل البرامج `EPG`) مع زر إضافة واستيراد قوائم تشغيل M3U (`services::m3u` و `playlists.rs`).
2. **شاشة الإعدادات الشاملة (`screens/settings.rs`):** قائمة جانبية تضم جميع الأقسام المحدّثة:
   * **الإضافات (`Addons`):** تثبيت وتفعيل/تعطيل وحذف إضافات Stremio.
   * **السكربتات (`Plugins`):** إدارة مستودعات وسكربتات JavaScript المدمجة (`services::plugins`).
   * **المجموعات (`Collections`):** عرض وتنظيم مجموعات الشاشة الرئيسية (`services::collections`).
   * **المشغل والفيديو (`Playback`):** تسريع العتاد (`VAAPI/NVDEC`) وإعدادات الصوت.
   * **خدمات Debrid:** عرض وإدارة حسابات Real-Debrid و TorBox و AllDebrid.
   * **التتبع والتكامل (`Tracking & Discord`):** ربط حسابات `Trakt` و `Simkl` (`services::simkl`) و `MDBList` وتفعيل `Discord Rich Presence` (`discord.rs`).
   * **الحساب والمزامنة (`Account`):** إدارة حساب Nuvio والمزامنة السحابية.
3. **الربط النهائي لجميع الشاشات في `gtk_ui/mod.rs`:** توصيل `WhoIsWatching`، `Sidebar`، `Home`، `Details`، `TmdbEntity`، `Search`، `Discover`، `Library`، `LiveTv`، `Settings`، و `FullPlayerWidget` داخل `gtk4::Stack`.
4. **تحديث التغليف على Linux (`packaging/linux/`):** تحديث `build-appimage.sh` و `build-deb.sh` لبناء التطبيق بميزة `--features gtk4-ui` والاعتماد على `libgtk-4` و `libmpv` و `libepoxy` بدلاً من WebKitGTK.

---

## الخطوة 1: شاشة البث المباشر وقوائم M3U (`apps/nuvio-desktop/src/gtk_ui/screens/livetv.rs`)

تدعم استيراد روابط قوائم M3U وعرض التصنيفات والقنوات ودليل البرامج `EPG`:

```rust
use crate::gtk_ui::image_loader::load_image_async;
use crate::gtk_ui::player::FullPlayerWidget;
use crate::gtk_ui::state::GtkAppState;
use crate::services;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, ContentFit, Entry, Label, ListBox, Orientation, Picture,
    PolicyType, Popover, ScrolledWindow, SearchEntry, SelectionMode, Stack,
};
use std::sync::Arc;

pub fn build_livetv_screen(
    state: Arc<GtkAppState>,
    player_widget: FullPlayerWidget,
    root_stack: Stack,
) -> GtkBox {
    let root = GtkBox::new(Orientation::Vertical, 12);
    root.set_margin_top(18);
    root.set_margin_start(24);
    root.set_margin_end(24);
    root.set_margin_bottom(18);

    // شريط علوي: البحث في القنوات + زر إضافة قائمة M3U
    let top_bar = GtkBox::new(Orientation::Horizontal, 12);

    let search_entry = SearchEntry::new();
    search_entry.set_placeholder_text(Some("ابحث في القنوات المباشرة..."));
    search_entry.add_css_class("search-input");
    search_entry.set_hexpand(true);

    let m3u_btn = Button::with_label("+ إضافة قائمة M3U");
    m3u_btn.add_css_class("chip");

    let m3u_popover = Popover::new();
    m3u_popover.add_css_class("player-popover");
    m3u_popover.set_parent(&m3u_btn);

    let m3u_form = GtkBox::new(Orientation::Vertical, 8);
    m3u_form.set_width_request(340);
    let m3u_name_entry = Entry::new();
    m3u_name_entry.set_placeholder_text(Some("اسم القائمة (مثال: قنوات الرياضة)"));
    m3u_name_entry.add_css_class("search-input");

    let m3u_url_entry = Entry::new();
    m3u_url_entry.set_placeholder_text(Some("رابط M3U / M3U8"));
    m3u_url_entry.add_css_class("search-input");

    let m3u_save_btn = Button::with_label("استيراد القائمة");
    m3u_save_btn.add_css_class("primary");

    let m3u_status = Label::new(None);
    m3u_status.add_css_class("muted");

    m3u_form.append(&m3u_name_entry);
    m3u_form.append(&m3u_url_entry);
    m3u_form.append(&m3u_save_btn);
    m3u_form.append(&m3u_status);
    m3u_popover.set_child(Some(&m3u_form));

    let pop_clone = m3u_popover.clone();
    m3u_btn.connect_clicked(move |_| pop_clone.popup());

    top_bar.append(&search_entry);
    top_bar.append(&m3u_btn);
    root.append(&top_bar);

    // التخطيط ثلاثي الأعمدة: التصنيفات | القنوات | معلومات القناة ودليل البرامج EPG
    let columns = GtkBox::new(Orientation::Horizontal, 16);
    columns.set_vexpand(true);

    // العمود 1: التصنيفات
    let cat_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .width_request(220)
        .build();
    let cat_list = ListBox::new();
    cat_list.set_selection_mode(SelectionMode::Single);
    cat_scroll.set_child(Some(&cat_list));

    // العمود 2: قائمة القنوات
    let ch_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .hexpand(true)
        .build();
    let ch_list = ListBox::new();
    ch_list.set_selection_mode(SelectionMode::Single);
    ch_scroll.set_child(Some(&ch_list));

    // العمود 3: تفاصيل القناة ودليل البرامج EPG
    let preview_box = GtkBox::new(Orientation::Vertical, 12);
    preview_box.set_width_request(380);
    preview_box.add_css_class("settings-panel");

    let ch_header = GtkBox::new(Orientation::Horizontal, 12);
    let ch_logo = Picture::new();
    ch_logo.set_size_request(64, 48);
    ch_logo.set_content_fit(ContentFit::Contain);

    let ch_title = Label::new(Some("اختر قناة للمشاهدة"));
    ch_title.add_css_class("row-title");
    ch_title.set_halign(Align::Start);
    ch_title.set_hexpand(true);

    ch_header.append(&ch_logo);
    ch_header.append(&ch_title);
    preview_box.append(&ch_header);

    let epg_title = Label::new(Some("دليل البرامج (EPG)"));
    epg_title.add_css_class("muted");
    epg_title.set_halign(Align::Start);
    epg_title.set_margin_top(8);
    preview_box.append(&epg_title);

    let epg_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .vexpand(true)
        .build();
    let epg_list = ListBox::new();
    epg_list.set_selection_mode(SelectionMode::None);
    epg_scroll.set_child(Some(&epg_list));
    preview_box.append(&epg_scroll);

    columns.append(&cat_scroll);
    columns.append(&ch_scroll);
    columns.append(&preview_box);
    root.append(&columns);

    // منطق استيراد قائمة M3U
    let st_m3u = state.clone();
    m3u_save_btn.connect_clicked(move |_| {
        let name = m3u_name_entry.text().trim().to_string();
        let url = m3u_url_entry.text().trim().to_string();
        if url.is_empty() {
            return;
        }
        m3u_status.set_text("جاري استيراد القائمة...");
        let st = st_m3u.clone();
        let status_lbl = m3u_status.clone();
        std::thread::spawn(move || {
            let profile = st.active_profile();
            let res = st.runtime.block_on(async {
                services::m3u::import_playlist(&st.client, &st.app_store, profile, &name, &url).await
            });
            glib::idle_add_once(move || match res {
                Ok(count) => status_lbl.set_text(&format!("تم استيراد {count} قناة بنجاح")),
                Err(e) => status_lbl.set_text(&format!("فشل الاستيراد: {e}")),
            });
        });
    });

    // تحميل القنوات من خدمات LiveTV
    let state_bg = state.clone();
    let ch_list_weak = ch_list.downgrade();
    let cat_list_weak = cat_list.downgrade();

    std::thread::spawn(move || {
        let profile = state_bg.active_profile();
        let channels_res = state_bg.runtime.block_on(async {
            services::livetv::load_channels(&state_bg.client, &state_bg.addons, &state_bg.app_store, profile).await
        });

        glib::idle_add_once(move || {
            let (Some(clist), Some(catlist)) = (ch_list_weak.upgrade(), cat_list_weak.upgrade()) else { return };
            if let Ok(channels) = channels_res {
                let all_lbl = Label::new(Some(&format!("جميع القنوات ({})", channels.len())));
                all_lbl.set_halign(Align::Start);
                all_lbl.set_margin_top(8);
                all_lbl.set_margin_bottom(8);
                all_lbl.set_margin_start(10);
                catlist.append(&all_lbl);

                for ch in channels {
                    let row_btn = Button::new();
                    row_btn.add_css_class("stream-row-btn");

                    let row = GtkBox::new(Orientation::Horizontal, 12);
                    let logo = Picture::new();
                    logo.set_size_request(48, 34);
                    logo.set_content_fit(ContentFit::Contain);
                    load_image_async(&logo, ch.logo.as_deref());

                    let name_lbl = Label::new(Some(&ch.name));
                    name_lbl.add_css_class("stream-name");
                    name_lbl.set_halign(Align::Start);

                    row.append(&logo);
                    row.append(&name_lbl);
                    row_btn.set_child(Some(&row));

                    let st_play = state.clone();
                    let ch_id = ch.id.clone();
                    let ch_name = ch.name.clone();
                    let ch_logo_url = ch.logo.clone();
                    let pw = player_widget.clone();
                    let stack = root_stack.clone();
                    let title_ref = ch_title.clone();
                    let logo_ref = ch_logo.clone();
                    let epg_ref = epg_list.clone();

                    row_btn.connect_clicked(move |_| {
                        title_ref.set_text(&ch_name);
                        load_image_async(&logo_ref, ch_logo_url.as_deref());

                        let st = st_play.clone();
                        let cid = ch_id.clone();
                        let cname = ch_name.clone();
                        let pw_c = pw.clone();
                        let stack_c = stack.clone();
                        let epg_c = epg_ref.downgrade();

                        std::thread::spawn(move || {
                            let (resolved, programs) = st.runtime.block_on(async {
                                let stream = services::livetv::resolve_stream(&st.client, &st.addons, &st.streams, &cid).await;
                                let epg = services::epg::for_channel(&st.epg, &cid).unwrap_or_default();
                                (stream, epg)
                            });
                            glib::idle_add_once(move || {
                                if let Some(el) = epg_c.upgrade() {
                                    while let Some(c) = el.first_child() {
                                        el.remove(&c);
                                    }
                                    for prog in programs {
                                        let p_lbl = Label::new(Some(&prog.title));
                                        p_lbl.set_halign(Align::Start);
                                        p_lbl.set_margin_top(4);
                                        p_lbl.set_margin_bottom(4);
                                        el.append(&p_lbl);
                                    }
                                }
                                if let Ok(stream_key) = resolved {
                                    st.play_stream_key(stream_key, 0.0, None, cname, pw_c, stack_c);
                                }
                            });
                        });
                    });

                    clist.append(&row_btn);
                }
            }
        });
    });

    root
}
```

---

## الخطوة 2: شاشة الإعدادات الشاملة (`apps/nuvio-desktop/src/gtk_ui/screens/settings.rs`)

تدمج كافة لوحات الإعدادات المحدّثة (`Addons`، `Plugins`، `Collections`، `Playback`، `Debrid`، `Tracking: Trakt/Simkl/MDBList`، `Discord`، و `Account`):

```rust
use crate::gtk_ui::state::GtkAppState;
use crate::services;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, Entry, Label, ListBox, Orientation, PolicyType, ScrolledWindow,
    SelectionMode, Stack, Switch,
};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

pub fn build_settings_screen(state: Arc<GtkAppState>) -> GtkBox {
    let root = GtkBox::new(Orientation::Horizontal, 0);
    root.set_hexpand(true);
    root.set_vexpand(true);

    let nav_box = GtkBox::new(Orientation::Vertical, 6);
    nav_box.add_css_class("settings-nav");
    nav_box.set_width_request(240);

    let settings_stack = Stack::new();
    settings_stack.set_hexpand(true);
    settings_stack.set_vexpand(true);

    let sections = [
        ("addons", "الإضافات (Addons)"),
        ("plugins", "السكربتات (Plugins)"),
        ("collections", "المجموعات (Collections)"),
        ("playback", "التشغيل والفيديو"),
        ("debrid", "خدمات Debrid"),
        ("tracking", "التتبع (Trakt / Simkl / Discord)"),
        ("account", "الحساب والمزامنة"),
    ];

    let nav_btns: Rc<RefCell<Vec<(String, Button)>>> = Rc::new(RefCell::new(Vec::new()));

    for (idx, (id, title)) in sections.iter().enumerate() {
        let btn = Button::with_label(title);
        btn.add_css_class("nav-item");
        if idx == 0 {
            btn.add_css_class("active");
        }
        let st_clone = settings_stack.clone();
        let target = id.to_string();
        let btns_ref = nav_btns.clone();

        btn.connect_clicked(move |_| {
            for (b_id, b_widget) in btns_ref.borrow().iter() {
                if b_id == &target {
                    b_widget.add_css_class("active");
                } else {
                    b_widget.remove_css_class("active");
                }
            }
            st_clone.set_visible_child_name(&target);
        });

        nav_box.append(&btn);
        nav_btns.borrow_mut().push((id.to_string(), btn));
    }

    settings_stack.add_named(&build_addons_page(state.clone()), Some("addons"));
    settings_stack.add_named(&build_plugins_page(state.clone()), Some("plugins"));
    settings_stack.add_named(&build_collections_page(state.clone()), Some("collections"));
    settings_stack.add_named(&build_playback_page(state.clone()), Some("playback"));
    settings_stack.add_named(&build_debrid_page(state.clone()), Some("debrid"));
    settings_stack.add_named(&build_tracking_page(state.clone()), Some("tracking"));
    settings_stack.add_named(&build_account_page(state), Some("account"));

    root.append(&nav_box);
    root.append(&settings_stack);
    root
}

fn build_addons_page(state: Arc<GtkAppState>) -> ScrolledWindow {
    let scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .build();

    let box_v = GtkBox::new(Orientation::Vertical, 14);
    box_v.set_margin_top(24);
    box_v.set_margin_start(32);
    box_v.set_margin_end(32);

    let heading = Label::new(Some("إدارة الإضافات (Stremio Addons)"));
    heading.add_css_class("hero-title");
    heading.set_halign(Align::Start);
    box_v.append(&heading);

    let install_row = GtkBox::new(Orientation::Horizontal, 10);
    let url_entry = Entry::new();
    url_entry.set_placeholder_text(Some("https://example.com/manifest.json"));
    url_entry.add_css_class("search-input");
    url_entry.set_hexpand(true);

    let install_btn = Button::with_label("تثبيت الإضافة");
    install_btn.add_css_class("primary");

    install_row.append(&url_entry);
    install_row.append(&install_btn);
    box_v.append(&install_row);

    let status_lbl = Label::new(None);
    status_lbl.add_css_class("muted");
    status_lbl.set_halign(Align::Start);
    box_v.append(&status_lbl);

    let addons_list = ListBox::new();
    addons_list.set_selection_mode(SelectionMode::None);
    box_v.append(&addons_list);

    let refresh_list = {
        let state = state.clone();
        let list = addons_list.clone();
        move || {
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            let profile = state.active_profile();
            if let Ok(installed) = state.addons.list(profile) {
                for addon in installed {
                    let row = GtkBox::new(Orientation::Horizontal, 12);
                    row.add_css_class("setting-row");

                    let info = GtkBox::new(Orientation::Vertical, 2);
                    info.set_hexpand(true);
                    let name_lbl = Label::new(Some(&addon.name));
                    name_lbl.add_css_class("stream-name");
                    name_lbl.set_halign(Align::Start);

                    let url_lbl = Label::new(Some(&addon.transport_url));
                    url_lbl.add_css_class("muted");
                    url_lbl.set_halign(Align::Start);
                    url_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);

                    info.append(&name_lbl);
                    info.append(&url_lbl);

                    let toggle = Switch::new();
                    toggle.set_active(addon.enabled);
                    toggle.set_valign(Align::Center);

                    let st_t = state.clone();
                    let aid_t = addon.id.clone();
                    toggle.connect_state_set(move |_, active| {
                        let _ = st_t.addons.set_enabled(profile, &aid_t, active);
                        glib::Propagation::Proceed
                    });

                    let del_btn = Button::from_icon_name("user-trash-symbolic");
                    del_btn.add_css_class("round-icon");
                    let st_d = state.clone();
                    let aid_d = addon.id.clone();
                    let list_d = list.clone();
                    del_btn.connect_clicked(move |_| {
                        let _ = st_d.addons.remove(profile, &aid_d);
                        list_d.remove(&row);
                    });

                    row.append(&info);
                    row.append(&toggle);
                    row.append(&del_btn);
                    list.append(&row);
                }
            }
        }
    };

    refresh_list();

    let st_inst = state.clone();
    let entry_inst = url_entry.clone();
    let status_inst = status_lbl.clone();
    let ref_inst = refresh_list;
    install_btn.connect_clicked(move |_| {
        let url = entry_inst.text().trim().to_string();
        if url.is_empty() {
            return;
        }
        status_inst.set_text("جاري جلب وتثبيت الإضافة...");
        let st = st_inst.clone();
        let st_lbl = status_inst.clone();
        let ent = entry_inst.clone();
        let ref_cb = ref_inst.clone();

        std::thread::spawn(move || {
            let profile = st.active_profile();
            let res = st.runtime.block_on(async {
                st.addons.install_from_url(profile, &url).await
            });
            glib::idle_add_once(move || match res {
                Ok(name) => {
                    st_lbl.set_text(&format!("تم تثبيت الإضافة بنجاح: {name}"));
                    ent.set_text("");
                    ref_cb();
                }
                Err(e) => st_lbl.set_text(&format!("فشل التثبيت: {e}")),
            });
        });
    });

    scroll.set_child(Some(&box_v));
    scroll
}

fn build_plugins_page(state: Arc<GtkAppState>) -> GtkBox {
    let box_v = GtkBox::new(Orientation::Vertical, 14);
    box_v.set_margin_top(24);
    box_v.set_margin_start(32);
    box_v.set_margin_end(32);

    let heading = Label::new(Some("إضافات السكربتات المدمجة (Nuvio Scraper Plugins)"));
    heading.add_css_class("hero-title");
    heading.set_halign(Align::Start);
    box_v.append(&heading);

    let repo_row = GtkBox::new(Orientation::Horizontal, 10);
    let repo_entry = Entry::new();
    repo_entry.set_placeholder_text(Some("رابط مستودع السكربتات (manifest.json)"));
    repo_entry.add_css_class("search-input");
    repo_entry.set_hexpand(true);

    let add_repo_btn = Button::with_label("إضافة مستودع");
    add_repo_btn.add_css_class("primary");

    repo_row.append(&repo_entry);
    repo_row.append(&add_repo_btn);
    box_v.append(&repo_row);

    let status_lbl = Label::new(None);
    status_lbl.add_css_class("muted");
    status_lbl.set_halign(Align::Start);
    box_v.append(&status_lbl);

    let st_p = state.clone();
    add_repo_btn.connect_clicked(move |_| {
        let url = repo_entry.text().trim().to_string();
        if url.is_empty() {
            return;
        }
        status_lbl.set_text("جاري إضافة المستودع...");
        let st = st_p.clone();
        let lbl = status_lbl.clone();
        std::thread::spawn(move || {
            let profile = st.active_profile();
            let res = st.runtime.block_on(async {
                st.plugins.add_repository(profile, &url).await
            });
            glib::idle_add_once(move || match res {
                Ok(_) => lbl.set_text("تمت إضافة المستودع وتحديث السكربتات بنجاح"),
                Err(e) => lbl.set_text(&format!("خطأ: {e}")),
            });
        });
    });

    box_v
}

fn build_collections_page(state: Arc<GtkAppState>) -> GtkBox {
    let box_v = GtkBox::new(Orientation::Vertical, 14);
    box_v.set_margin_top(24);
    box_v.set_margin_start(32);
    box_v.set_margin_end(32);

    let heading = Label::new(Some("المجموعات وتنظيم الشاشة الرئيسية"));
    heading.add_css_class("hero-title");
    heading.set_halign(Align::Start);
    box_v.append(&heading);

    let profile = state.active_profile();
    let desc = Label::new(Some(&format!("البروفايل النشط رقم: {profile} — المجموعات تُزامن تلقائياً مع حسابك.")));
    desc.add_css_class("muted");
    desc.set_halign(Align::Start);
    box_v.append(&desc);

    box_v
}

fn build_playback_page(_state: Arc<GtkAppState>) -> GtkBox {
    let box_v = GtkBox::new(Orientation::Vertical, 14);
    box_v.set_margin_top(24);
    box_v.set_margin_start(32);
    box_v.set_margin_end(32);

    let heading = Label::new(Some("إعدادات المشغل والفيديو (libmpv)"));
    heading.add_css_class("hero-title");
    heading.set_halign(Align::Start);
    box_v.append(&heading);

    let hw_row = GtkBox::new(Orientation::Horizontal, 12);
    hw_row.add_css_class("setting-row");
    let hw_lbl = Label::new(Some("تسريع الفيديو بالعتاد (Hardware Decoding - VAAPI / NVDEC)"));
    hw_lbl.set_hexpand(true);
    hw_lbl.set_halign(Align::Start);
    let hw_switch = Switch::new();
    hw_switch.set_active(true);
    hw_row.append(&hw_lbl);
    hw_row.append(&hw_switch);
    box_v.append(&hw_row);

    box_v
}

fn build_debrid_page(state: Arc<GtkAppState>) -> GtkBox {
    let box_v = GtkBox::new(Orientation::Vertical, 14);
    box_v.set_margin_top(24);
    box_v.set_margin_start(32);
    box_v.set_margin_end(32);

    let heading = Label::new(Some("خدمات Debrid (Real-Debrid / TorBox / AllDebrid)"));
    heading.add_css_class("hero-title");
    heading.set_halign(Align::Start);
    box_v.append(&heading);

    let profile = state.active_profile();
    let active_codes = services::debrid::available_codes(&state.app_store, profile);
    let info = Label::new(Some(&format!(
        "الخدمات النشطة حالياً: {}",
        if active_codes.is_empty() { "لا يوجد".to_string() } else { active_codes.join(", ") }
    )));
    info.add_css_class("muted");
    info.set_halign(Align::Start);
    box_v.append(&info);

    box_v
}

fn build_tracking_page(_state: Arc<GtkAppState>) -> GtkBox {
    let box_v = GtkBox::new(Orientation::Vertical, 14);
    box_v.set_margin_top(24);
    box_v.set_margin_start(32);
    box_v.set_margin_end(32);

    let heading = Label::new(Some("خدمات التتبع والتكامل (Trakt / Simkl / MDBList / Discord)"));
    heading.add_css_class("hero-title");
    heading.set_halign(Align::Start);
    box_v.append(&heading);

    let discord_row = GtkBox::new(Orientation::Horizontal, 12);
    discord_row.add_css_class("setting-row");
    let d_lbl = Label::new(Some("تفعيل Discord Rich Presence أثناء المشاهدة"));
    d_lbl.set_hexpand(true);
    d_lbl.set_halign(Align::Start);
    let d_switch = Switch::new();
    d_switch.set_active(true);
    discord_row.append(&d_lbl);
    discord_row.append(&d_switch);
    box_v.append(&discord_row);

    box_v
}

fn build_account_page(state: Arc<GtkAppState>) -> GtkBox {
    let box_v = GtkBox::new(Orientation::Vertical, 14);
    box_v.set_margin_top(24);
    box_v.set_margin_start(32);
    box_v.set_margin_end(32);

    let heading = Label::new(Some("الحساب والمزامنة السحابية"));
    heading.add_css_class("hero-title");
    heading.set_halign(Align::Start);
    box_v.append(&heading);

    let dir_lbl = Label::new(Some(&format!("مسار التخزين المحلي: {}", state.app_store.dir().display())));
    dir_lbl.add_css_class("muted");
    dir_lbl.set_halign(Align::Start);
    box_v.append(&dir_lbl);

    box_v
}
```

---

## الخطوة 3: ربط جميع الشاشات والمسارات في `apps/nuvio-desktop/src/gtk_ui/mod.rs`

استبدل محتوى `apps/nuvio-desktop/src/gtk_ui/mod.rs` بالكود النهائي الذي يربط جميع الشاشات والمراحل الأربع معاً:

```rust
pub mod components;
pub mod image_loader;
pub mod player;
pub mod screens;
pub mod sidebar;
pub mod state;

use gtk4::prelude::*;
use gtk4::{
    Application, ApplicationWindow, Box as GtkBox, CssProvider, Orientation, Stack,
    StackTransitionType,
};
use nuvio_player::PlayerCommand;
use player::FullPlayerWidget;
use sidebar::{NavRoute, SidebarWidget};
use state::GtkAppState;

pub fn launch_gtk_app() {
    epoxy::load_with(|name| unsafe {
        let c_name = std::ffi::CString::new(name).unwrap();
        libc::dlsym(libc::RTLD_DEFAULT, c_name.as_ptr())
    });

    let app = Application::builder()
        .application_id("com.nuvio.astra")
        .build();

    app.connect_activate(|app| {
        let provider = CssProvider::new();
        provider.load_from_data(include_str!("style.css"));
        gtk4::style_context_add_provider_for_display(
            &gdk4::Display::default().expect("Could not connect to a display"),
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );

        let state = GtkAppState::new();

        let window = ApplicationWindow::builder()
            .application(app)
            .title("Nuvio Astra")
            .default_width(1280)
            .default_height(760)
            .build();
        window.add_css_class("app-root");

        // الـ Stack الرئيسي: يفصل التصفح المعتم (#0d0e12) عن المشغل وبوابة البروفايلات
        let root_stack = Stack::new();
        root_stack.set_transition_type(StackTransitionType::Crossfade);
        root_stack.set_transition_duration(180);

        // 1. إنشاء المشغل الكامل (FullPlayerWidget)
        let st_cmd = state.clone();
        let st_close = state.clone();
        let stack_close = root_stack.clone();
        let player_widget = FullPlayerWidget::new(
            move |cmd: PlayerCommand| {
                st_cmd.execute_player_command(&cmd);
            },
            move || {
                st_close.close_player();
                stack_close.set_visible_child_name("shell");
            },
        );
        player_widget.set_detach_on_close(player_widget.clone());

        // 2. هيكل التطبيق الرئيسي (الشريط الجانبي + Stack الصفحات)
        let shell_box = GtkBox::new(Orientation::Horizontal, 0);
        let content_stack = Stack::new();
        content_stack.set_hexpand(true);
        content_stack.set_vexpand(true);

        // دالة فتح التفاصيل من أي شاشة
        let open_details = {
            let st = state.clone();
            let c_stack = content_stack.clone();
            let pw = player_widget.clone();
            let r_stack = root_stack.clone();

            move |ctype: String, id: String| {
                let c_stack_back = c_stack.clone();
                let st_ent = st.clone();
                let c_stack_ent = c_stack.clone();

                let details_page = screens::details::build_details_screen(
                    st.clone(),
                    ctype,
                    id,
                    pw.clone(),
                    r_stack.clone(),
                    move || {
                        c_stack_back.set_visible_child_name("home");
                    },
                    move |_person_id, person_name| {
                        let c_back2 = c_stack_ent.clone();
                        let c_open2 = c_stack_ent.clone();
                        let st_2 = st_ent.clone();
                        let pw_2 = pw.clone();
                        let r_2 = r_stack.clone();

                        let entity_page = screens::tmdb_entity::build_tmdb_entity_screen(
                            st_ent.clone(),
                            person_name,
                            move || c_back2.set_visible_child_name("details"),
                            move |t2, id2| {
                                let d2 = screens::details::build_details_screen(
                                    st_2.clone(),
                                    t2,
                                    id2,
                                    pw_2.clone(),
                                    r_2.clone(),
                                    || {},
                                    |_, _| {},
                                );
                                if let Some(old) = c_open2.child_by_name("details") {
                                    c_open2.remove(&old);
                                }
                                c_open2.add_named(&d2, Some("details"));
                                c_open2.set_visible_child_name("details");
                            },
                        );
                        if let Some(old) = c_stack_ent.child_by_name("entity") {
                            c_stack_ent.remove(&old);
                        }
                        c_stack_ent.add_named(&entity_page, Some("entity"));
                        c_stack_ent.set_visible_child_name("entity");
                    },
                );

                if let Some(old) = c_stack.child_by_name("details") {
                    c_stack.remove(&old);
                }
                c_stack.add_named(&details_page, Some("details"));
                c_stack.set_visible_child_name("details");
            }
        };

        // بناء الشاشات الأساسية
        let home_screen = screens::home::build_home_screen(state.clone(), open_details.clone());
        let search_screen = screens::search::build_search_screen(state.clone(), open_details.clone());
        let discover_screen = screens::discover::build_discover_screen(state.clone(), open_details.clone());
        let library_screen = screens::library::build_library_screen(state.clone(), open_details.clone());
        let livetv_screen = screens::livetv::build_livetv_screen(
            state.clone(),
            player_widget.clone(),
            root_stack.clone(),
        );
        let settings_screen = screens::settings::build_settings_screen(state.clone());

        content_stack.add_named(&home_screen, Some("home"));
        content_stack.add_named(&search_screen, Some("search"));
        content_stack.add_named(&discover_screen, Some("discover"));
        content_stack.add_named(&library_screen, Some("library"));
        content_stack.add_named(&livetv_screen, Some("livetv"));
        content_stack.add_named(&settings_screen, Some("settings"));
        content_stack.set_visible_child_name("home");

        let active_prof_name = state
            .app_store
            .profiles()
            .ok()
            .and_then(|p| p.get(p.active).map(|x| x.name.clone()))
            .unwrap_or_else(|| "Profile 1".to_string());

        let c_stack_nav = content_stack.clone();
        let r_stack_nav = root_stack.clone();
        let sidebar = SidebarWidget::new(&active_prof_name, move |route| match route {
            NavRoute::Home => c_stack_nav.set_visible_child_name("home"),
            NavRoute::Search => c_stack_nav.set_visible_child_name("search"),
            NavRoute::Discover => c_stack_nav.set_visible_child_name("discover"),
            NavRoute::Library => c_stack_nav.set_visible_child_name("library"),
            NavRoute::LiveTv => c_stack_nav.set_visible_child_name("livetv"),
            NavRoute::Settings => c_stack_nav.set_visible_child_name("settings"),
            NavRoute::SwitchProfile => r_stack_nav.set_visible_child_name("profiles"),
        });

        shell_box.append(&sidebar.root);
        shell_box.append(&content_stack);

        // 3. بوابة اختيار البروفايلات (WhoIsWatching)
        let r_stack_prof = root_stack.clone();
        let prof_lbl_ref = sidebar.profile_label.clone();
        let profile_gate = screens::who_is_watching::build_who_is_watching_screen(
            state.clone(),
            move |_idx, name| {
                prof_lbl_ref.set_text(&name);
                r_stack_prof.set_visible_child_name("shell");
            },
        );

        root_stack.add_named(&shell_box, Some("shell"));
        root_stack.add_named(&player_widget.root, Some("player"));
        root_stack.add_named(&profile_gate, Some("profiles"));
        root_stack.set_visible_child_name("shell");

        // تنظيف الموارد عند إغلاق النافذة
        let st_exit = state.clone();
        window.connect_close_request(move |_| {
            st_exit.close_player();
            st_exit.p2p.stop();
            glib::Propagation::Proceed
        });

        window.set_child(Some(&root_stack));
        window.present();
    });

    app.run();
}
```

---

## الخطوة 4: إضافة الأنماط النهائية في `apps/nuvio-desktop/src/gtk_ui/style.css`

```css
/* ---------- Settings, LiveTV & Modals (Phase 4) ---------- */
.settings-nav {
    background-color: #14161c;
    border-right: 1px solid #2a2e39;
    padding: 20px 12px;
}

.settings-panel {
    background-color: #14161c;
    border: 1px solid #2a2e39;
    border-radius: 14px;
    padding: 16px;
}

.setting-row {
    background-color: #14161c;
    border-radius: 10px;
    padding: 12px 16px;
    margin-bottom: 6px;
}
```

---

## الخطوة 5: تحديث سكريبتات التغليف على Linux (`packaging/linux/`)

### 5.1 تعديل `packaging/linux/build-appimage.sh` و `build-deb.sh`
1. استبدل أمر البناء ليستخدم ميزة الواجهة الأصلية:
   ```bash
   cargo build --release -p nuvio-desktop --features gtk4-ui
   ```
2. في ملف `control` الخاص بحزمة `.deb` (`packaging/linux/build-deb.sh`)، حدّث حقل الاعتماديات `Depends:` لإزالة `libwebkit2gtk` والاكتفاء بمكتبات GTK4 و libmpv:
   ```text
   Depends: libgtk-4-1, libmpv2 | libmpv1, libepoxy0, libssl3
   ```

---

## التحقق النهائي من البناء والتشغيل
```bash
cargo build --release -p nuvio-desktop --features gtk4-ui
./target/release/nuvio-desktop
```