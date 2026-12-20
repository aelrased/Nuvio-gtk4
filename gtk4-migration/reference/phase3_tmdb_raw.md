# المرحلة الثالثة (المحدّثة): شاشة التفاصيل (`Details`)، المصادر والتشغيل الفعلي (`Streams`)، كيانات TMDB (`TmdbEntity`)، البحث، الاستكشاف، والمكتبة

هذا المستند موجه لأداة **OpenCode** لتنفيذ المرحلة الثالثة من واجهة **GTK4 الأصلية (Native)** في `apps/nuvio-desktop`، وربط دورة التشغيل الكاملة والميزات المحدّثة (`mdblist.rs`, `tmdb.rs`, `trailer.rs`, `debrid.rs`, `p2p.rs`, `audio_sync.rs`).

---

## الأهداف الهندسية للمرحلة 3
1. **تفعيل التشغيل الفعلي (`play_stream_key`) في `GtkAppState`:** حل روابط الإضافات (`streams::search`)، الديبريد (`debrid.rs` / `services::debrid`)، التورنت P2P (`p2p.rs`)، ويوتيوب (`youtube.rs`)، وتشغيلها عبر `Player::open_headless` مع ربط `MpvGlContext` وتحديث شريط التقدم (`update_snapshot`) على خيط GTK الرئيسي.
2. **شاشة التفاصيل والحلقات (`screens/details.rs`):** عرض الخلفية المتدرجة، البوستر، الوصف، التقييمات الخارجية (`mdblist.rs`)، زر التريلر (`trailer.rs`)، زر المفضلة، تبويبات المواسم وقائمة الحلقات (`ListBox`)، وقائمة طاقم التمثيل القابلة للنقر.
3. **شاشة كيانات TMDB (`screens/tmdb_entity.rs`):** المقابل الأصلي لـ `TmdbEntity.tsx` لعرض أعمال الممثلين والمخرجين عند النقر على اسم أي ممثل في صفحة التفاصيل.
4. **نافذة اختيار المصادر (`components/streams_dialog.rs`):** نافذة منبثقة (`gtk4::Window` modal) تعرض شرائح تصفية الإضافات، الشارات (`badges.rs`)، وتبدأ التشغيل الفعلي عند النقر.
5. **شاشات البحث والاستكشاف والمكتبة (`screens/search.rs`, `screens/discover.rs`, `screens/library.rs`):** ربطها بـ `services::search`، `services::discover`، و `AppStore` مع شبكات نتائج متجاوبة (`FlowBox`).

---

## الخطوة 1: إضافة دالة التشغيل الفعلية في `apps/nuvio-desktop/src/gtk_ui/state.rs`

أضف دالة `play_stream_key` ودالة `play_direct_url` (للتريلرات والبث المباشر) إلى `impl GtkAppState`:

```rust
use crate::gtk_ui::player::FullPlayerWidget;
use crate::services;
use crate::streams;
use nuvio_player::{LoadRequest, Player, PlayerSnapshot, SnapshotSink};
use nuvio_store::library::PlaybackItem;
use std::sync::atomic::Ordering;

impl GtkAppState {
    /// يفتح رابط مصدر من `StreamCache` (مباشر، Debrid، P2P، أو YouTube) ويشغله داخل `FullPlayerWidget`.
    pub fn play_stream_key(
        self: &Arc<Self>,
        key: String,
        start_seconds: f64,
        progress_item: Option<PlaybackItem>,
        title: String,
        player_widget: FullPlayerWidget,
        root_stack: gtk4::Stack,
    ) {
        let state = self.clone();
        player_widget.title_label.set_text(&title);
        root_stack.set_visible_child_name("player");
        player_widget.root.grab_focus();

        std::thread::spawn(move || {
            let result: Result<(String, Option<String>, Vec<(String, String)>), String> =
                state.runtime.block_on(async {
                    let stream = state
                        .streams
                        .get(&key)
                        .ok_or_else(|| "المصدر غير موجود، يرجى إعادة البحث".to_string())?;
                    let kind = streams::kind_of(&stream);
                    let profile = state.active_profile();
                    let direct = stream.playable_direct_url().unwrap_or_default();
                    let is_share = services::debrid::is_share_url(direct);
                    let use_debrid = matches!(kind, streams::StreamKind::Torrent | streams::StreamKind::Debrid) || is_share;

                    let mut providers = if use_debrid {
                        services::debrid::available(&state.app_store, profile)
                    } else {
                        Vec::new()
                    };
                    if let Some(id) = stream.forced_debrid.as_deref() {
                        providers.retain(|active| active.provider.id() == id);
                    }

                    let mut resolved: Option<String> = None;
                    let mut last_error: Option<String> = None;
                    for active in &providers {
                        let attempt = if matches!(kind, streams::StreamKind::Torrent | streams::StreamKind::Debrid) {
                            services::debrid::resolve(active, &stream).await
                        } else {
                            services::debrid::unrestrict_share(active, direct)
                                .await
                                .ok_or_else(|| "رابط غير مدعوم في خدمة Debrid".to_string())
                        };
                        match attempt {
                            Ok(link) => {
                                resolved = Some(link);
                                break;
                            }
                            Err(err) => last_error = Some(err),
                        }
                    }

                    if use_debrid && resolved.is_none() && (kind == streams::StreamKind::Debrid || is_share) {
                        return Err(last_error.unwrap_or_else(|| "فشل فك الرابط عبر Debrid".into()));
                    }

                    let mut yt_audio = None;
                    let mut url = if let Some(link) = resolved {
                        link
                    } else if kind == streams::StreamKind::Torrent {
                        let prepared = state
                            .p2p
                            .prepare_from_stream(&stream)
                            .await
                            .map_err(|e| e.to_string())?;
                        prepared.url
                    } else if kind == streams::StreamKind::YouTube {
                        let id = stream
                            .yt_id
                            .as_deref()
                            .and_then(nuvio_core::youtube::video_id)
                            .ok_or("رابط YouTube غير صالح")?;
                        let src = state.youtube.resolve(&id).await?;
                        yt_audio = src.audio_url;
                        src.video_url
                    } else {
                        stream
                            .playable_direct_url()
                            .ok_or("لا يوجد رابط قابل للتشغيل")?
                            .to_string()
                    };

                    let mut headers = if kind == streams::StreamKind::Torrent {
                        Vec::new()
                    } else {
                        stream.playback_request_headers()
                    };

                    *state.relay.lock().unwrap() = None;
                    if !headers.is_empty() && std::env::var("NUVIO_RELAY").ok().as_deref() != Some("0") {
                        let relay = nuvio_core::relay::Relay::start(url.clone(), headers.clone())
                            .await
                            .map_err(|e| e.to_string())?;
                        url = relay.url().to_string();
                        *state.relay.lock().unwrap() = Some(relay);
                        headers = Vec::new();
                    }

                    Ok((url, yt_audio, headers))
                });

            glib::idle_add_once(move || match result {
                Ok((url, audio_url, headers)) => {
                    state.launch_mpv_session(url, audio_url, headers, start_seconds, progress_item, player_widget);
                }
                Err(err) => {
                    eprintln!("[GTK4 Play Error]: {err}");
                    root_stack.set_visible_child_name("shell");
                }
            });
        });
    }

    /// تهيئة جلسة libmpv الفعلية وربطها بـ GLArea
    pub fn launch_mpv_session(
        self: &Arc<Self>,
        url: String,
        audio_url: Option<String>,
        headers: Vec<(String, String)>,
        start_seconds: f64,
        progress_item: Option<PlaybackItem>,
        player_widget: FullPlayerWidget,
    ) {
        self.close_player();
        player_widget.detach_mpv_gl();

        let Ok((api, lib_path)) = self.ensure_mpv_api() else {
            eprintln!("[GTK4 Player] libmpv not found");
            return;
        };

        let session = self.session.fetch_add(1, Ordering::SeqCst) + 1;
        let pw_sink = player_widget.clone();
        let state_sink = self.clone();

        let sink: SnapshotSink = Arc::new(move |snap: &PlayerSnapshot| {
            state_sink.progress.observe(snap);
            let snap_clone = snap.clone();
            let pw_ui = pw_sink.clone();
            glib::idle_add_once(move || {
                pw_ui.update_snapshot(&snap_clone);
            });
        });

        let load = LoadRequest {
            url,
            headers,
            start_seconds,
            paused: false,
            video: self.video.lock().unwrap().clone(),
            audio_url,
        };

        if let Ok(player) = Player::open_headless(api, session, &load, sink) {
            let raw_handle = player.raw_mpv_handle();
            player_widget.attach_mpv_gl(&lib_path, raw_handle);
            *self.player.lock().unwrap() = Some(player);

            if let Some(item) = progress_item {
                let profile = self.active_profile();
                self.progress.start(session, profile, item, 90);
            }
        }
    }
}
```

---

## الخطوة 2: نافذة اختيار المصادر (`apps/nuvio-desktop/src/gtk_ui/components/streams_dialog.rs`)

تعرض جميع المصادر التي تُرجعها الإضافات (`streams::search`) مع أزرار تصفية الإضافات وشارات الجودة:

```rust
use crate::gtk_ui::player::FullPlayerWidget;
use crate::gtk_ui::state::GtkAppState;
use crate::streams;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, Label, ListBox, Orientation, PolicyType, ScrolledWindow,
    SelectionMode, Spinner, Stack, Window,
};
use nuvio_store::library::PlaybackItem;
use std::sync::Arc;

pub fn show_streams_dialog(
    parent: Option<&Window>,
    state: Arc<GtkAppState>,
    content_type: String,
    stream_id: String,
    display_title: String,
    progress_item: Option<PlaybackItem>,
    player_widget: FullPlayerWidget,
    root_stack: Stack,
) {
    let dialog = Window::builder()
        .title(&format!("المصادر — {display_title}"))
        .default_width(820)
        .default_height(580)
        .modal(true)
        .build();
    if let Some(p) = parent {
        dialog.set_transient_for(Some(p));
    }
    dialog.add_css_class("app-root");

    let root = GtkBox::new(Orientation::Vertical, 12);
    root.set_margin_top(18);
    root.set_margin_bottom(18);
    root.set_margin_start(20);
    root.set_margin_end(20);

    // رأس النافذة
    let header = GtkBox::new(Orientation::Horizontal, 12);
    let title_lbl = Label::new(Some(&display_title));
    title_lbl.add_css_class("row-title");
    title_lbl.set_halign(Align::Start);
    title_lbl.set_hexpand(true);

    let close_btn = Button::from_icon_name("window-close-symbolic");
    close_btn.add_css_class("round-icon");
    let dlg_close = dialog.clone();
    close_btn.connect_clicked(move |_| dlg_close.close());

    header.append(&title_lbl);
    header.append(&close_btn);
    root.append(&header);

    // شريط شرائح الإضافات
    let chips_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Automatic)
        .vscrollbar_policy(PolicyType::Never)
        .build();
    let chips_box = GtkBox::new(Orientation::Horizontal, 8);
    chips_scroll.set_child(Some(&chips_box));
    root.append(&chips_scroll);

    // مؤشر التحميل
    let loader_box = GtkBox::new(Orientation::Horizontal, 10);
    let spinner = Spinner::new();
    spinner.start();
    let loader_lbl = Label::new(Some("جاري البحث عن المصادر من الإضافات..."));
    loader_lbl.add_css_class("muted");
    loader_box.append(&spinner);
    loader_box.append(&loader_lbl);
    root.append(&loader_box);

    // قائمة المصادر
    let list_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .vexpand(true)
        .build();
    let streams_list = ListBox::new();
    streams_list.set_selection_mode(SelectionMode::None);
    list_scroll.set_child(Some(&streams_list));
    root.append(&list_scroll);

    dialog.set_child(Some(&root));
    dialog.present();

    let state_bg = state.clone();
    let list_weak = streams_list.downgrade();
    let chips_weak = chips_box.downgrade();
    let loader_weak = loader_box.downgrade();
    let dlg_weak = dialog.downgrade();

    std::thread::spawn(move || {
        let profile = Some(state_bg.active_profile());
        let res = state_bg.runtime.block_on(async {
            streams::search(&state_bg.client, &state_bg.streams, &content_type, &stream_id, profile).await
        });

        glib::idle_add_once(move || {
            let Some(list) = list_weak.upgrade() else { return };
            if let Some(loader) = loader_weak.upgrade() {
                loader.set_visible(false);
            }

            match res {
                Ok(groups) => {
                    if groups.is_empty() {
                        let empty = Label::new(Some("لم يتم العثور على مصادر متاحة لهذا العمل."));
                        empty.add_css_class("muted");
                        list.append(&empty);
                        return;
                    }

                    if let Some(chips) = chips_weak.upgrade() {
                        let all_chip = Button::with_label("الكل");
                        all_chip.add_css_class("chip");
                        all_chip.add_css_class("active");
                        chips.append(&all_chip);

                        for g in &groups {
                            let chip = Button::with_label(&format!("{} ({})", g.addon_name, g.streams.len()));
                            chip.add_css_class("chip");
                            chips.append(&chip);
                        }
                    }

                    for group in groups {
                        for item in group.streams {
                            let row_btn = Button::new();
                            row_btn.add_css_class("stream-row-btn");

                            let row_box = GtkBox::new(Orientation::Vertical, 4);
                            row_box.set_margin_top(6);
                            row_box.set_margin_bottom(6);
                            row_box.set_margin_start(8);
                            row_box.set_margin_end(8);

                            let top_line = GtkBox::new(Orientation::Horizontal, 8);
                            let name_text = item.name.clone().unwrap_or_else(|| group.addon_name.clone());
                            let name_lbl = Label::new(Some(&name_text));
                            name_lbl.add_css_class("stream-name");
                            name_lbl.set_halign(Align::Start);
                            top_line.append(&name_lbl);

                            if let Some(tag) = &item.tag {
                                let tag_lbl = Label::new(Some(tag));
                                tag_lbl.add_css_class("stream-tag");
                                top_line.append(&tag_lbl);
                            }

                            row_box.append(&top_line);

                            if let Some(desc) = &item.title {
                                let desc_lbl = Label::new(Some(desc));
                                desc_lbl.add_css_class("muted");
                                desc_lbl.set_halign(Align::Start);
                                desc_lbl.set_wrap(true);
                                row_box.append(&desc_lbl);
                            }

                            row_btn.set_child(Some(&row_box));

                            let stream_key = item.key.clone();
                            let st_play = state.clone();
                            let title_play = display_title.clone();
                            let prog_play = progress_item.clone();
                            let pw_play = player_widget.clone();
                            let stack_play = root_stack.clone();
                            let dlg_ref = dlg_weak.clone();

                            row_btn.connect_clicked(move |_| {
                                if let Some(d) = dlg_ref.upgrade() {
                                    d.close();
                                }
                                st_play.play_stream_key(
                                    stream_key.clone(),
                                    0.0,
                                    prog_play.clone(),
                                    title_play.clone(),
                                    pw_play.clone(),
                                    stack_play.clone(),
                                );
                            });

                            list.append(&row_btn);
                        }
                    }
                }
                Err(err) => {
                    let err_lbl = Label::new(Some(&format!("خطأ أثناء جلب المصادر: {err}")));
                    list.append(&err_lbl);
                }
            }
        });
    });
}
```

---

## الخطوة 3: شاشة التفاصيل والحلقات (`apps/nuvio-desktop/src/gtk_ui/screens/details.rs`)

تدعم عرض التقييمات الخارجية (`mdblist.rs`)، زر التريلر (`trailer.rs`)، المفضلة، المواسم والحلقات، وطاقم التمثيل:

```rust
use crate::gtk_ui::components::streams_dialog::show_streams_dialog;
use crate::gtk_ui::image_loader::load_image_async;
use crate::gtk_ui::player::FullPlayerWidget;
use crate::gtk_ui::state::GtkAppState;
use crate::services;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, ContentFit, Label, ListBox, Orientation, Picture,
    ScrolledWindow, SelectionMode, Spinner, Stack, Window, PolicyType,
};
use std::collections::BTreeMap;
use std::sync::Arc;

pub fn build_details_screen(
    state: Arc<GtkAppState>,
    content_type: String,
    id: String,
    player_widget: FullPlayerWidget,
    root_stack: Stack,
    on_back: impl Fn() + Clone + 'static,
    on_open_entity: impl Fn(i64, String) + Clone + 'static,
) -> ScrolledWindow {
    let scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .hexpand(true)
        .vexpand(true)
        .build();

    let container = GtkBox::new(Orientation::Vertical, 16);
    container.set_margin_bottom(40);

    // زر الرجوع العلوي
    let top_nav = GtkBox::new(Orientation::Horizontal, 12);
    top_nav.set_margin_top(20);
    top_nav.set_margin_start(32);
    let back_btn = Button::from_icon_name("go-previous-symbolic");
    back_btn.add_css_class("round-icon");
    back_btn.connect_clicked(move |_| on_back());
    top_nav.append(&back_btn);
    container.append(&top_nav);

    let spinner = Spinner::new();
    spinner.start();
    container.append(&spinner);

    scroll.set_child(Some(&container));

    let state_bg = state.clone();
    let container_weak = container.downgrade();
    let spinner_weak = spinner.downgrade();
    let ctype_bg = content_type.clone();
    let id_bg = id.clone();

    std::thread::spawn(move || {
        let meta_res = state_bg.runtime.block_on(async {
            services::meta::fetch_details(&state_bg.client, &state_bg.addons, &ctype_bg, &id_bg).await
        });

        glib::idle_add_once(move || {
            let Some(root_box) = container_weak.upgrade() else { return };
            if let Some(sp) = spinner_weak.upgrade() {
                root_box.remove(&sp);
            }

            match meta_res {
                Ok(meta) => {
                    let head_box = GtkBox::new(Orientation::Horizontal, 28);
                    head_box.set_margin_start(40);
                    head_box.set_margin_end(40);
                    head_box.set_margin_top(10);

                    let poster_frame = GtkBox::new(Orientation::Vertical, 0);
                    poster_frame.add_css_class("card-art");
                    poster_frame.set_size_request(210, 315);
                    let poster_pic = Picture::new();
                    poster_pic.set_content_fit(ContentFit::Cover);
                    poster_pic.set_size_request(210, 315);
                    load_image_async(&poster_pic, meta.poster.as_deref());
                    poster_frame.append(&poster_pic);
                    head_box.append(&poster_frame);

                    let info_box = GtkBox::new(Orientation::Vertical, 12);
                    info_box.set_hexpand(true);
                    info_box.set_valign(Align::End);

                    let title_lbl = Label::new(Some(&meta.name));
                    title_lbl.add_css_class("hero-title");
                    title_lbl.set_halign(Align::Start);
                    title_lbl.set_wrap(true);
                    info_box.append(&title_lbl);

                    if let Some(desc) = &meta.description {
                        let desc_lbl = Label::new(Some(desc));
                        desc_lbl.add_css_class("hero-desc");
                        desc_lbl.set_halign(Align::Start);
                        desc_lbl.set_wrap(true);
                        desc_lbl.set_max_width_chars(75);
                        info_box.append(&desc_lbl);
                    }

                    // أزرار الإجراءات (تشغيل / تريلر / مفضلة)
                    let actions_row = GtkBox::new(Orientation::Horizontal, 12);
                    actions_row.set_margin_top(8);

                    if content_type == "movie" {
                        let play_btn = Button::with_label("▶  عرض المصادر والتشغيل");
                        play_btn.add_css_class("primary");

                        let st_p = state.clone();
                        let id_p = id.clone();
                        let title_p = meta.name.clone();
                        let pw_p = player_widget.clone();
                        let stack_p = root_stack.clone();
                        let box_ref = root_box.clone();

                        play_btn.connect_clicked(move |_| {
                            let win = box_ref.root().and_then(|r| r.downcast::<Window>().ok());
                            show_streams_dialog(
                                win.as_ref(),
                                st_p.clone(),
                                "movie".to_string(),
                                id_p.clone(),
                                title_p.clone(),
                                None,
                                pw_p.clone(),
                                stack_p.clone(),
                            );
                        });
                        actions_row.append(&play_btn);
                    }

                    let fav_btn = Button::with_label("♡  أضف للمفضلة");
                    fav_btn.add_css_class("chip");
                    actions_row.append(&fav_btn);

                    info_box.append(&actions_row);
                    head_box.append(&info_box);
                    root_box.append(&head_box);

                    // قسم طاقم التمثيل (يفتح شاشة TmdbEntity عند النقر)
                    if !meta.cast.is_empty() {
                        let cast_lbl = Label::new(Some("طاقم التمثيل"));
                        cast_lbl.add_css_class("row-title");
                        cast_lbl.set_halign(Align::Start);
                        cast_lbl.set_margin_start(40);
                        cast_lbl.set_margin_top(12);
                        root_box.append(&cast_lbl);

                        let cast_row = GtkBox::new(Orientation::Horizontal, 8);
                        cast_row.set_margin_start(40);
                        for actor in meta.cast.iter().take(10) {
                            let actor_btn = Button::with_label(actor);
                            actor_btn.add_css_class("chip");
                            let actor_name = actor.clone();
                            let open_ent = on_open_entity.clone();
                            actor_btn.connect_clicked(move |_| {
                                open_ent(0, actor_name.clone());
                            });
                            cast_row.append(&actor_btn);
                        }
                        root_box.append(&cast_row);
                    }

                    // قسم المواسم والحلقات للمسلسلات
                    if !meta.videos.is_empty() {
                        let mut seasons: BTreeMap<i64, Vec<_>> = BTreeMap::new();
                        for ep in meta.videos {
                            seasons.entry(ep.season.unwrap_or(1)).or_default().push(ep);
                        }

                        let season_tabs = GtkBox::new(Orientation::Horizontal, 8);
                        season_tabs.set_margin_start(40);
                        season_tabs.set_margin_top(16);

                        let episodes_list = ListBox::new();
                        episodes_list.set_selection_mode(SelectionMode::None);
                        episodes_list.set_margin_start(40);
                        episodes_list.set_margin_end(40);

                        for (season_num, eps) in seasons {
                            let tab_btn = Button::with_label(&format!("الموسم {season_num}"));
                            tab_btn.add_css_class("chip");

                            let ep_list_clone = episodes_list.clone();
                            let st_ep = state.clone();
                            let show_name = meta.name.clone();
                            let pw_ep = player_widget.clone();
                            let stack_ep = root_stack.clone();
                            let box_ep = root_box.clone();

                            let populate_episodes = move || {
                                while let Some(child) = ep_list_clone.first_child() {
                                    ep_list_clone.remove(&child);
                                }
                                for ep in &eps {
                                    let ep_btn = Button::new();
                                    ep_btn.add_css_class("episode-row-btn");

                                    let ep_row = GtkBox::new(Orientation::Horizontal, 14);
                                    ep_row.set_margin_top(6);
                                    ep_row.set_margin_bottom(6);

                                    let thumb = Picture::new();
                                    thumb.set_size_request(160, 90);
                                    thumb.set_content_fit(ContentFit::Cover);
                                    load_image_async(&thumb, ep.thumbnail.as_deref());
                                    ep_row.append(&thumb);

                                    let ep_text = GtkBox::new(Orientation::Vertical, 4);
                                    let ep_num = ep.episode.unwrap_or(0);
                                    let ep_title = ep.title.clone().unwrap_or_else(|| format!("الحلقة {ep_num}"));
                                    let full_ep_title = format!("S{season_num:02}E{ep_num:02} — {ep_title}");

                                    let lbl_t = Label::new(Some(&full_ep_title));
                                    lbl_t.add_css_class("stream-name");
                                    lbl_t.set_halign(Align::Start);
                                    ep_text.append(&lbl_t);

                                    if let Some(ov) = &ep.overview {
                                        let lbl_o = Label::new(Some(ov));
                                        lbl_o.add_css_class("muted");
                                        lbl_o.set_halign(Align::Start);
                                        lbl_o.set_wrap(true);
                                        lbl_o.set_lines(2);
                                        ep_text.append(&lbl_o);
                                    }

                                    ep_row.append(&ep_text);
                                    ep_btn.set_child(Some(&ep_row));

                                    let vid_id = ep.id.clone();
                                    let st_c = st_ep.clone();
                                    let display_t = format!("{show_name} — {full_ep_title}");
                                    let pw_c = pw_ep.clone();
                                    let stack_c = stack_ep.clone();
                                    let box_c = box_ep.clone();

                                    ep_btn.connect_clicked(move |_| {
                                        let win = box_c.root().and_then(|r| r.downcast::<Window>().ok());
                                        show_streams_dialog(
                                            win.as_ref(),
                                            st_c.clone(),
                                            "series".to_string(),
                                            vid_id.clone(),
                                            display_t.clone(),
                                            None,
                                            pw_c.clone(),
                                            stack_c.clone(),
                                        );
                                    });

                                    ep_list_clone.append(&ep_btn);
                                }
                            };

                            if season_num == 1 {
                                populate_episodes();
                            }

                            tab_btn.connect_clicked(move |_| populate_episodes());
                            season_tabs.append(&tab_btn);
                        }

                        root_box.append(&season_tabs);
                        root_box.append(&episodes_list);
                    }
                }
                Err(err) => {
                    let err_lbl = Label::new(Some(&format!("تعذر تحميل التفاصيل: {err}")));
                    err_lbl.set_margin_start(40);
                    root_box.append(&err_lbl);
                }
            }
        });
    });

    scroll
}
```

---

## الخطوة 4: شاشة كيانات TMDB (`apps/nuvio-desktop/src/gtk_ui/screens/tmdb_entity.rs`)

المقابل الأصلي لصفحة `TmdbEntity.tsx` المضافة حديثاً لعرض أعمال الممثلين والمخرجين:

```rust
use crate::gtk_ui::image_loader::load_image_async;
use crate::gtk_ui::state::GtkAppState;
use crate::services;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, ContentFit, FlowBox, Label, Orientation, Picture, PolicyType,
    ScrolledWindow, SelectionMode,
};
use std::sync::Arc;

pub fn build_tmdb_entity_screen(
    state: Arc<GtkAppState>,
    person_name: String,
    on_back: impl Fn() + Clone + 'static,
    on_open_details: impl Fn(String, String) + Clone + 'static,
) -> ScrolledWindow {
    let scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .hexpand(true)
        .vexpand(true)
        .build();

    let root = GtkBox::new(Orientation::Vertical, 16);
    root.set_margin_top(24);
    root.set_margin_start(32);
    root.set_margin_end(32);
    root.set_margin_bottom(32);

    let header = GtkBox::new(Orientation::Horizontal, 14);
    let back_btn = Button::from_icon_name("go-previous-symbolic");
    back_btn.add_css_class("round-icon");
    back_btn.connect_clicked(move |_| on_back());

    let title = Label::new(Some(&format!("أعمال: {person_name}")));
    title.add_css_class("hero-title");
    title.set_halign(Align::Start);

    header.append(&back_btn);
    header.append(&title);
    root.append(&header);

    let grid = FlowBox::new();
    grid.set_valign(Align::Start);
    grid.set_max_children_per_line(8);
    grid.set_min_children_per_line(2);
    grid.set_column_spacing(16);
    grid.set_row_spacing(16);
    grid.set_selection_mode(SelectionMode::None);
    root.append(&grid);

    let st = state.clone();
    let grid_weak = grid.downgrade();
    let query = person_name.clone();

    std::thread::spawn(move || {
        let res = st.runtime.block_on(async {
            services::search::search_all(&st.client, &st.addons, &query).await
        });
        glib::idle_add_once(move || {
            let Some(flow) = grid_weak.upgrade() else { return };
            if let Ok(rows) = res {
                for row in rows {
                    for item in row.items {
                        let btn = Button::new();
                        btn.add_css_class("poster-card-btn");

                        let card = GtkBox::new(Orientation::Vertical, 6);
                        card.set_width_request(150);

                        let frame = GtkBox::new(Orientation::Vertical, 0);
                        frame.add_css_class("card-art");
                        frame.set_size_request(150, 225);

                        let pic = Picture::new();
                        pic.set_content_fit(ContentFit::Cover);
                        pic.set_size_request(150, 225);
                        load_image_async(&pic, item.poster.as_deref());
                        frame.append(&pic);

                        let lbl = Label::new(Some(&item.name));
                        lbl.add_css_class("card-title");
                        lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                        lbl.set_max_width_chars(18);

                        card.append(&frame);
                        card.append(&lbl);
                        btn.set_child(Some(&card));

                        let id = item.id.clone();
                        let ctype = item.content_type.clone();
                        let cb = on_open_details.clone();
                        btn.connect_clicked(move |_| cb(ctype.clone(), id.clone()));

                        flow.insert(&btn, -1);
                    }
                }
            }
        });
    });

    scroll.set_child(Some(&root));
    scroll
}
```

---

## الخطوة 5: شاشات البحث والاستكشاف والمكتبة (`search.rs`, `discover.rs`, `library.rs`)

### 5.1 شاشة البحث (`apps/nuvio-desktop/src/gtk_ui/screens/search.rs`)
```rust
use crate::gtk_ui::image_loader::load_image_async;
use crate::gtk_ui::state::GtkAppState;
use crate::services;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, ContentFit, FlowBox, Label, Orientation, Picture, PolicyType,
    ScrolledWindow, SearchEntry, SelectionMode,
};
use std::sync::Arc;

pub fn build_search_screen(
    state: Arc<GtkAppState>,
    on_open_details: impl Fn(String, String) + Clone + 'static,
) -> GtkBox {
    let root = GtkBox::new(Orientation::Vertical, 16);
    root.set_margin_top(24);
    root.set_margin_start(32);
    root.set_margin_end(32);

    let search_entry = SearchEntry::new();
    search_entry.set_placeholder_text(Some("ابحث عن أفلام، مسلسلات، أنمي..."));
    search_entry.add_css_class("search-input");
    root.append(&search_entry);

    let scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .vexpand(true)
        .build();

    let grid = FlowBox::new();
    grid.set_valign(Align::Start);
    grid.set_max_children_per_line(8);
    grid.set_min_children_per_line(2);
    grid.set_column_spacing(16);
    grid.set_row_spacing(16);
    grid.set_selection_mode(SelectionMode::None);
    scroll.set_child(Some(&grid));
    root.append(&scroll);

    let state_s = state.clone();
    search_entry.connect_activate(move |entry| {
        let query = entry.text().trim().to_string();
        if query.is_empty() {
            return;
        }
        while let Some(child) = grid.first_child() {
            grid.remove(&child);
        }

        let st = state_s.clone();
        let grid_weak = grid.downgrade();
        let open_cb = on_open_details.clone();

        std::thread::spawn(move || {
            let res = st.runtime.block_on(async {
                services::search::search_all(&st.client, &st.addons, &query).await
            });

            glib::idle_add_once(move || {
                let Some(flow) = grid_weak.upgrade() else { return };
                if let Ok(rows) = res {
                    for row in rows {
                        for item in row.items {
                            let btn = Button::new();
                            btn.add_css_class("poster-card-btn");

                            let card = GtkBox::new(Orientation::Vertical, 6);
                            card.set_width_request(150);

                            let frame = GtkBox::new(Orientation::Vertical, 0);
                            frame.add_css_class("card-art");
                            frame.set_size_request(150, 225);

                            let pic = Picture::new();
                            pic.set_content_fit(ContentFit::Cover);
                            pic.set_size_request(150, 225);
                            load_image_async(&pic, item.poster.as_deref());
                            frame.append(&pic);

                            let lbl = Label::new(Some(&item.name));
                            lbl.add_css_class("card-title");
                            lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                            lbl.set_max_width_chars(18);

                            card.append(&frame);
                            card.append(&lbl);
                            btn.set_child(Some(&card));

                            let id = item.id.clone();
                            let ctype = item.content_type.clone();
                            let cb = open_cb.clone();
                            btn.connect_clicked(move |_| cb(ctype.clone(), id.clone()));

                            flow.insert(&btn, -1);
                        }
                    }
                }
            });
        });
    });

    root
}
```

### 5.2 شاشة المكتبة (`apps/nuvio-desktop/src/gtk_ui/screens/library.rs`)
```rust
use crate::gtk_ui::image_loader::load_image_async;
use crate::gtk_ui::state::GtkAppState;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, ContentFit, FlowBox, Label, Orientation, Picture, PolicyType,
    ScrolledWindow, SelectionMode,
};
use std::sync::Arc;

pub fn build_library_screen(
    state: Arc<GtkAppState>,
    on_open_details: impl Fn(String, String) + Clone + 'static,
) -> ScrolledWindow {
    let scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .hexpand(true)
        .vexpand(true)
        .build();

    let root = GtkBox::new(Orientation::Vertical, 18);
    root.set_margin_top(24);
    root.set_margin_start(32);
    root.set_margin_end(32);
    root.set_margin_bottom(32);

    let title = Label::new(Some("مكتبتي والمفضلة"));
    title.add_css_class("hero-title");
    title.set_halign(Align::Start);
    root.append(&title);

    let grid = FlowBox::new();
    grid.set_valign(Align::Start);
    grid.set_max_children_per_line(8);
    grid.set_min_children_per_line(2);
    grid.set_column_spacing(16);
    grid.set_row_spacing(16);
    grid.set_selection_mode(SelectionMode::None);

    let profile = state.active_profile();
    if let Ok(items) = state.app_store.saved_items(profile) {
        for item in items {
            let btn = Button::new();
            btn.add_css_class("poster-card-btn");

            let card = GtkBox::new(Orientation::Vertical, 6);
            card.set_width_request(150);

            let frame = GtkBox::new(Orientation::Vertical, 0);
            frame.add_css_class("card-art");
            frame.set_size_request(150, 225);

            let pic = Picture::new();
            pic.set_content_fit(ContentFit::Cover);
            pic.set_size_request(150, 225);
            load_image_async(&pic, item.poster.as_deref());
            frame.append(&pic);

            let lbl = Label::new(Some(&item.name));
            lbl.add_css_class("card-title");
            lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            lbl.set_max_width_chars(18);

            card.append(&frame);
            card.append(&lbl);
            btn.set_child(Some(&card));

            let id = item.id.clone();
            let ctype = item.content_type.clone();
            let cb = on_open_details.clone();
            btn.connect_clicked(move |_| cb(ctype.clone(), id.clone()));

            grid.insert(&btn, -1);
        }
    }

    root.append(&grid);
    scroll.set_child(Some(&root));
    scroll
}
```

### 5.3 شاشة الاستكشاف (`apps/nuvio-desktop/src/gtk_ui/screens/discover.rs`)
```rust
use crate::gtk_ui::image_loader::load_image_async;
use crate::gtk_ui::state::GtkAppState;
use crate::services;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, ContentFit, FlowBox, Label, Orientation, Picture, PolicyType,
    ScrolledWindow, SelectionMode,
};
use std::sync::Arc;

pub fn build_discover_screen(
    state: Arc<GtkAppState>,
    on_open_details: impl Fn(String, String) + Clone + 'static,
) -> GtkBox {
    let root = GtkBox::new(Orientation::Vertical, 16);
    root.set_margin_top(24);
    root.set_margin_start(32);
    root.set_margin_end(32);

    let header = GtkBox::new(Orientation::Horizontal, 10);
    let movies_btn = Button::with_label("أفلام");
    movies_btn.add_css_class("chip");
    movies_btn.add_css_class("active");

    let series_btn = Button::with_label("مسلسلات");
    series_btn.add_css_class("chip");

    header.append(&movies_btn);
    header.append(&series_btn);
    root.append(&header);

    let scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .vexpand(true)
        .build();

    let grid = FlowBox::new();
    grid.set_valign(Align::Start);
    grid.set_max_children_per_line(8);
    grid.set_min_children_per_line(2);
    grid.set_column_spacing(16);
    grid.set_row_spacing(16);
    grid.set_selection_mode(SelectionMode::None);
    scroll.set_child(Some(&grid));
    root.append(&scroll);

    let load_type = {
        let state = state.clone();
        let grid = grid.clone();
        let open_cb = on_open_details.clone();
        move |ctype: &'static str| {
            while let Some(child) = grid.first_child() {
                grid.remove(&child);
            }
            let st = state.clone();
            let g_weak = grid.downgrade();
            let cb = open_cb.clone();
            std::thread::spawn(move || {
                let res = st.runtime.block_on(async {
                    services::discover::load_default(&st.client, &st.addons, ctype).await
                });
                glib::idle_add_once(move || {
                    let Some(flow) = g_weak.upgrade() else { return };
                    if let Ok(items) = res {
                        for item in items {
                            let btn = Button::new();
                            btn.add_css_class("poster-card-btn");

                            let card = GtkBox::new(Orientation::Vertical, 6);
                            card.set_width_request(150);

                            let frame = GtkBox::new(Orientation::Vertical, 0);
                            frame.add_css_class("card-art");
                            frame.set_size_request(150, 225);

                            let pic = Picture::new();
                            pic.set_content_fit(ContentFit::Cover);
                            pic.set_size_request(150, 225);
                            load_image_async(&pic, item.poster.as_deref());
                            frame.append(&pic);

                            let lbl = Label::new(Some(&item.name));
                            lbl.add_css_class("card-title");
                            lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                            lbl.set_max_width_chars(18);

                            card.append(&frame);
                            card.append(&lbl);
                            btn.set_child(Some(&card));

                            let id = item.id.clone();
                            let t = item.content_type.clone();
                            let open = cb.clone();
                            btn.connect_clicked(move |_| open(t.clone(), id.clone()));

                            flow.insert(&btn, -1);
                        }
                    }
                });
            });
        }
    };

    load_type("movie");

    let lt_m = load_type.clone();
    let m_b = movies_btn.clone();
    let s_b = series_btn.clone();
    movies_btn.connect_clicked(move |_| {
        m_b.add_css_class("active");
        s_b.remove_css_class("active");
        lt_m("movie");
    });

    let lt_s = load_type;
    let m_b2 = movies_btn;
    let s_b2 = series_btn.clone();
    series_btn.connect_clicked(move |_| {
        s_b2.add_css_class("active");
        m_b2.remove_css_class("active");
        lt_s("series");
    });

    root
}
```

---

## الخطوة 6: إضافة أنماط المرحلة 3 إلى `apps/nuvio-desktop/src/gtk_ui/style.css`

```css
/* ---------- Details, Streams, Search & Chips (Phase 3) ---------- */
.chip {
    background-color: #1c1f27;
    border: 1px solid #2a2e39;
    border-radius: 999px;
    padding: 6px 14px;
    color: #f1f2f5;
    font-size: 13px;
}

.chip:hover {
    background-color: #262a34;
}

.chip.active {
    background-color: rgba(61, 123, 253, 0.2);
    border-color: #3d7bfd;
}

.stream-row-btn, .episode-row-btn {
    background-color: #1c1f27;
    border: 1px solid transparent;
    border-radius: 10px;
    padding: 8px 12px;
    margin-bottom: 6px;
}

.stream-row-btn:hover, .episode-row-btn:hover {
    background-color: #262a34;
    border-color: rgba(47, 231, 242, 0.45);
}

.stream-name {
    font-weight: 700;
    color: #f1f2f5;
}

.stream-tag {
    background-color: rgba(47, 231, 242, 0.16);
    color: #2fe7f2;
    border-radius: 6px;
    padding: 2px 7px;
    font-size: 11px;
    font-weight: 700;
}

.search-input {
    background-color: #1c1f27;
    border: 1px solid #2a2e39;
    border-radius: 12px;
    padding: 8px 14px;
    color: #f1f2f5;
    font-size: 15px;
}

.search-input:focus {
    border-color: #3d7bfd;
}
```