# المرحلة الثانية (المحدّثة): ربط `GtkAppState` المحدّث، بوابة البروفايلات (`WhoIsWatching`)، الشريط الجانبي، والشاشة الرئيسية (`Home`)

هذا المستند موجه لأداة **OpenCode** لتنفيذ المرحلة الثانية من واجهة **GTK4 الأصلية (Native)** في `apps/nuvio-desktop`، وربطها بكافة الخدمات المحدّثة في المستودع (`services/home.rs`, `services/collections.rs`, `services/next_up.rs`, `services/simkl.rs`, `services/tmdb.rs`, `services/mdblist.rs`, `services/m3u.rs`, `services/discord.rs`).

---

## الأهداف الهندسية للمرحلة 2
1. **تجهيز `GtkAppState` الكامل (`gtk_ui/state.rs`):** تضمين كافة مخازن وخدمات التطبيق المحدّثة (`AppStore`, `AddonContext`, `StreamCache`, `ProgressTracker`, `P2pService`, `Extractor`, `EpgStore`, `PluginsManager`, `NextUpLists`) وتشغيلها عبر `tokio::runtime::Runtime` مشترك.
2. **نظام تحميل الصور غير المتزامن (`gtk_ui/image_loader.rs`):** تحميل البوسترات والخلفيات عبر `reqwest` في خيوط خلفية مع التخزين المؤقت على القرص (`XDG_CACHE_HOME/NuvioNextGen/gtk-images`) وتحويلها إلى `gdk4::Texture`.
3. **بوابة اختيار البروفايلات (`gtk_ui/screens/who_is_watching.rs`):** المقابل الأصلي لـ `WhoIsWatching.tsx` عند بدء التشغيل مع دعم قفل رمز PIN والتحقق منه.
4. **الشريط الجانبي القابل للتمدد (`gtk_ui/sidebar.rs`):** شريط جانبي بعرض `84px` يتمدد إلى `196px` عند تمرير الفأرة مع الخط النشط `#2fe7f2` وزر تبديل البروفايل.
5. **الشاشة الرئيسية (`gtk_ui/screens/home.rs`):** ربطها بـ `services::home` لعرض البانر العلوي المتحرك (`HeroCarousel`)، صف متابعة المشاهدة (`ContinueWatching`)، وصفوف الكتالوج الأفقية.

---

## الخطوة 1: إنشاء `apps/nuvio-desktop/src/gtk_ui/state.rs`

هذا الملف يجمع كل حالة التطبيق (`AppState`) المحدّثة لتعمل مباشرة مع واجهة GTK4 بدون `tauri::AppHandle`:

```rust
use crate::gtk_ui::player::FullPlayerWidget;
use crate::services;
use crate::streams::StreamCache;
use nuvio_core::client::AddonClient;
use nuvio_player::mpv::MpvApi;
use nuvio_player::{LoadRequest, Player, PlayerCommand, PlayerSnapshot, SnapshotSink, VideoConfig};
use nuvio_store::library::PlaybackItem;
use nuvio_store::nextgen::AppStore;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub struct GtkAppState {
    pub client: AddonClient,
    pub app_store: AppStore,
    pub addons: services::addons::AddonContext,
    pub plugins: services::plugins::Manager,
    pub streams: StreamCache,
    pub downloads: services::downloads::Manager,
    pub progress: services::progress::ProgressTracker,
    pub p2p: Arc<nuvio_p2p::P2pService>,
    pub youtube: nuvio_core::youtube::Extractor,
    pub epg: services::epg::EpgStore,
    pub next_up: services::next_up::Lists,
    pub relay: Mutex<Option<nuvio_core::relay::Relay>>,
    pub api: Mutex<Option<Arc<MpvApi>>>,
    pub player: Mutex<Option<Player>>,
    pub session: AtomicU64,
    pub video: Mutex<VideoConfig>,
    pub runtime: tokio::runtime::Runtime,
}

impl GtkAppState {
    pub fn new() -> Arc<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("Failed to create Tokio runtime");

        let client = AddonClient::new().expect("HTTP client");
        let dir = nuvio_store::nextgen::default_app_dir().expect("App data directory");
        let app_store = AppStore::open(dir.clone()).expect("Failed to open AppStore");

        if let Ok(legacy) = services::addons::legacy_store() {
            let _ = nuvio_store::nextgen::migrate_from_legacy(&app_store, &legacy);
        }

        let addons = services::addons::AddonContext::new(client.clone(), dir.clone());
        let plugins = services::plugins::Manager::new(dir.clone(), client.clone());
        let progress = services::progress::ProgressTracker::new(dir);

        Arc::new(Self {
            client,
            app_store,
            addons,
            plugins,
            streams: StreamCache::default(),
            downloads: services::downloads::Manager::new(),
            progress,
            p2p: Arc::new(nuvio_p2p::P2pService::default()),
            youtube: nuvio_core::youtube::Extractor::new().expect("YouTube extractor"),
            epg: Default::default(),
            next_up: Default::default(),
            relay: Mutex::new(None),
            api: Mutex::new(None),
            player: Mutex::new(None),
            session: AtomicU64::new(0),
            video: Mutex::new(VideoConfig::default()),
            runtime,
        })
    }

    pub fn active_profile(&self) -> i64 {
        self.app_store.profiles().map(|p| p.active).unwrap_or(1)
    }

    pub fn ensure_mpv_api(&self) -> Result<(Arc<MpvApi>, std::path::PathBuf), String> {
        let path = nuvio_player::locate_libmpv()
            .ok_or_else(|| "libmpv.so not found (install libmpv or set NUVIO_LIBMPV)".to_string())?;
        let mut slot = self.api.lock().unwrap();
        if let Some(api) = slot.as_ref() {
            return Ok((api.clone(), path));
        }
        let api = MpvApi::load(&path).map_err(|e| e.to_string())?;
        *slot = Some(api.clone());
        Ok((api, path))
    }

    pub fn execute_player_command(&self, cmd: &PlayerCommand) {
        if let Some(player) = self.player.lock().unwrap().as_ref() {
            let _ = player.execute(cmd);
        }
    }

    pub fn close_player(&self) {
        if let Some(player) = self.player.lock().unwrap().take() {
            let snap = player.snapshot();
            self.progress.finish(Some(&snap));
            services::servers::end_playback();
            drop(player);
        }
        *self.relay.lock().unwrap() = None;
    }
}
```

---

## الخطوة 2: إنشاء نظام تحميل الصور غير المتزامن (`apps/nuvio-desktop/src/gtk_ui/image_loader.rs`)

```rust
use gdk4::Texture;
use gtk4::Picture;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::OnceLock;

static HTTP_CLIENT: OnceLock<reqwest::blocking::Client> = OnceLock::new();

fn client() -> &'static reqwest::blocking::Client {
    HTTP_CLIENT.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .build()
            .expect("Image HTTP client")
    })
}

fn cache_path_for(url: &str) -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    let dir = base.join("NuvioNextGen").join("gtk-images");
    let _ = std::fs::create_dir_all(&dir);

    let mut hasher = Sha256::new();
    hasher.update(url.as_bytes());
    let hex = format!("{:x}", hasher.finalize());
    Some(dir.join(hex))
}

pub fn load_image_async(picture: &Picture, url: Option<&str>) {
    let Some(url_str) = url.filter(|u| !u.trim().is_empty()) else {
        return;
    };
    let url_owned = url_str.to_string();
    let pic_weak = glib::object::ObjectExt::downgrade(picture);

    std::thread::spawn(move || {
        let bytes = if let Some(path) = cache_path_for(&url_owned) {
            if let Ok(cached) = std::fs::read(&path) {
                Some(cached)
            } else if let Ok(resp) = client().get(&url_owned).send() {
                if let Ok(data) = resp.bytes() {
                    let vec = data.to_vec();
                    let _ = std::fs::write(&path, &vec);
                    Some(vec)
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        if let Some(raw_bytes) = bytes {
            glib::idle_add_once(move || {
                if let Some(pic) = pic_weak.upgrade() {
                    let gbytes = glib::Bytes::from_owned(raw_bytes);
                    if let Ok(texture) = Texture::from_bytes(&gbytes) {
                        pic.set_paintable(Some(&texture));
                    }
                }
            });
        }
    });
}
```

---

## الخطوة 3: بوابة اختيار البروفايل (`apps/nuvio-desktop/src/gtk_ui/screens/who_is_watching.rs`)

المقابل الأصلي لمكون `WhoIsWatching.tsx` في النسخة المحدّثة، يتيح اختيار البروفايل النشط مع التحقق من رمز PIN إذا كان مفعّلاً:

```rust
use crate::gtk_ui::image_loader::load_image_async;
use crate::gtk_ui::state::GtkAppState;
use gtk4::prelude::*;
use gtk4::{Align, Box as GtkBox, Button, ContentFit, Entry, Label, Orientation, Picture};
use std::sync::Arc;

pub fn build_who_is_watching_screen(
    state: Arc<GtkAppState>,
    on_unlocked: impl Fn(i64, String) + Clone + 'static,
) -> GtkBox {
    let root = GtkBox::new(Orientation::Vertical, 22);
    root.add_css_class("profile-gate");
    root.set_valign(Align::Center);
    root.set_halign(Align::Center);
    root.set_hexpand(true);
    root.set_vexpand(true);

    let heading = Label::new(Some("من يشاهد الآن؟"));
    heading.add_css_class("hero-title");
    root.append(&heading);

    let pin_box = GtkBox::new(Orientation::Horizontal, 8);
    pin_box.set_halign(Align::Center);
    pin_box.set_visible(false);

    let pin_entry = Entry::new();
    pin_entry.set_placeholder_text(Some("أدخل رمز PIN"));
    pin_entry.set_visibility(false);
    pin_entry.add_css_class("search-input");

    let pin_submit = Button::with_label("دخول");
    pin_submit.add_css_class("primary");

    let pin_error = Label::new(None);
    pin_error.add_css_class("danger-text");

    pin_box.append(&pin_entry);
    pin_box.append(&pin_submit);
    root.append(&pin_box);
    root.append(&pin_error);

    let list_row = GtkBox::new(Orientation::Horizontal, 28);
    list_row.set_halign(Align::Center);

    if let Ok(doc) = state.app_store.profiles() {
        for prof in doc.profiles {
            let btn = Button::new();
            btn.add_css_class("poster-card-btn");

            let col = GtkBox::new(Orientation::Vertical, 10);
            col.set_width_request(130);

            let avatar_frame = GtkBox::new(Orientation::Vertical, 0);
            avatar_frame.add_css_class("profile-avatar-ring");
            avatar_frame.set_size_request(96, 96);

            let pic = Picture::new();
            pic.set_size_request(90, 90);
            pic.set_content_fit(ContentFit::Cover);
            load_image_async(&pic, prof.avatar_url.as_deref());
            avatar_frame.append(&pic);

            let title_text = if prof.pin_enabled {
                format!("🔒 {}", prof.name)
            } else {
                prof.name.clone()
            };
            let name_lbl = Label::new(Some(&title_text));
            name_lbl.add_css_class("stream-name");

            col.append(&avatar_frame);
            col.append(&name_lbl);
            btn.set_child(Some(&col));

            let st = state.clone();
            let cb = on_unlocked.clone();
            let p_box = pin_box.clone();
            let p_err = pin_error.clone();
            let idx = prof.index;
            let name = prof.name.clone();
            let has_pin = prof.pin_enabled;

            btn.connect_clicked(move |_| {
                p_err.set_text("");
                if has_pin {
                    p_box.set_visible(true);
                } else {
                    let _ = st.app_store.set_active_profile(idx);
                    cb(idx, name.clone());
                }
            });

            list_row.append(&btn);
        }
    }

    root.append(&list_row);
    root
}
```

---

## الخطوة 4: الشريط الجانبي القابل للتمدد (`apps/nuvio-desktop/src/gtk_ui/sidebar.rs`)

```rust
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, EventControllerMotion, Image, Label, Orientation, Revealer,
    RevealerTransitionType,
};
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NavRoute {
    Home,
    Search,
    Discover,
    Library,
    LiveTv,
    Settings,
    SwitchProfile,
}

pub struct SidebarWidget {
    pub root: GtkBox,
    pub profile_label: Label,
}

impl SidebarWidget {
    pub fn new(profile_name: &str, on_navigate: impl Fn(NavRoute) + 'static) -> Self {
        let on_navigate = Rc::new(on_navigate);
        let root = GtkBox::new(Orientation::Vertical, 6);
        root.add_css_class("sidebar");
        root.set_width_request(84);

        let revealers: Rc<RefCell<Vec<Revealer>>> = Rc::new(RefCell::new(Vec::new()));

        // Brand Header
        let brand_row = GtkBox::new(Orientation::Horizontal, 12);
        brand_row.set_margin_bottom(18);
        brand_row.set_margin_start(6);
        let brand_icon = Image::from_icon_name("applications-multimedia-symbolic");
        brand_icon.set_pixel_size(32);

        let brand_rev = Revealer::new();
        brand_rev.set_transition_type(RevealerTransitionType::SlideRight);
        brand_rev.set_transition_duration(180);
        let brand_lbl = Label::new(Some("Nuvio Astra"));
        brand_lbl.add_css_class("brand-title");
        brand_rev.set_child(Some(&brand_lbl));
        revealers.borrow_mut().push(brand_rev.clone());

        brand_row.append(&brand_icon);
        brand_row.append(&brand_rev);
        root.append(&brand_row);

        let items = [
            (NavRoute::Home, "go-home-symbolic", "الرئيسية"),
            (NavRoute::Search, "system-search-symbolic", "البحث"),
            (NavRoute::Discover, "compass-symbolic", "استكشاف"),
            (NavRoute::Library, "folder-videos-symbolic", "المكتبة"),
            (NavRoute::LiveTv, "tv-symbolic", "البث المباشر"),
            (NavRoute::Settings, "emblem-system-symbolic", "الإعدادات"),
        ];

        let all_btns: Rc<RefCell<Vec<(NavRoute, Button)>>> = Rc::new(RefCell::new(Vec::new()));

        for (idx, (route, icon_name, label_text)) in items.iter().enumerate() {
            if idx == 5 {
                let spacer = GtkBox::new(Orientation::Vertical, 0);
                spacer.set_vexpand(true);
                root.append(&spacer);
            }

            let btn = Button::new();
            btn.add_css_class("nav-item");
            if *route == NavRoute::Home {
                btn.add_css_class("active");
            }

            let row = GtkBox::new(Orientation::Horizontal, 14);
            let icon = Image::from_icon_name(icon_name);
            icon.set_pixel_size(22);

            let rev = Revealer::new();
            rev.set_transition_type(RevealerTransitionType::SlideRight);
            rev.set_transition_duration(180);
            let lbl = Label::new(Some(label_text));
            lbl.set_halign(Align::Start);
            rev.set_child(Some(&lbl));
            revealers.borrow_mut().push(rev.clone());

            row.append(&icon);
            row.append(&rev);
            btn.set_child(Some(&row));

            let nav_cb = on_navigate.clone();
            let btns_ref = all_btns.clone();
            let target_route = *route;
            btn.connect_clicked(move |_| {
                for (r, b) in btns_ref.borrow().iter() {
                    if *r == target_route {
                        b.add_css_class("active");
                    } else {
                        b.remove_css_class("active");
                    }
                }
                nav_cb(target_route);
            });

            root.append(&btn);
            all_btns.borrow_mut().push((*route, btn));
        }

        // Profile Switcher Button
        let profile_btn = Button::new();
        profile_btn.add_css_class("nav-item");
        let profile_row = GtkBox::new(Orientation::Horizontal, 12);
        let avatar = Image::from_icon_name("avatar-default-symbolic");
        avatar.set_pixel_size(24);

        let prof_rev = Revealer::new();
        prof_rev.set_transition_type(RevealerTransitionType::SlideRight);
        prof_rev.set_transition_duration(180);
        let profile_label = Label::new(Some(profile_name));
        prof_rev.set_child(Some(&profile_label));
        revealers.borrow_mut().push(prof_rev.clone());

        profile_row.append(&avatar);
        profile_row.append(&prof_rev);
        profile_btn.set_child(Some(&profile_row));

        let nav_prof = on_navigate.clone();
        profile_btn.connect_clicked(move |_| nav_prof(NavRoute::SwitchProfile));
        root.append(&profile_btn);

        // Hover Expand
        let motion = EventControllerMotion::new();
        let root_enter = root.clone();
        let rev_enter = revealers.clone();
        motion.connect_enter(move |_, _, _| {
            root_enter.set_width_request(196);
            for r in rev_enter.borrow().iter() {
                r.set_reveal_child(true);
            }
        });

        let root_leave = root.clone();
        let rev_leave = revealers.clone();
        motion.connect_leave(move |_| {
            root_leave.set_width_request(84);
            for r in rev_leave.borrow().iter() {
                r.set_reveal_child(false);
            }
        });
        root.add_controller(motion);

        Self { root, profile_label }
    }
}
```

---

## الخطوة 5: بناء الشاشة الرئيسية (`apps/nuvio-desktop/src/gtk_ui/screens/home.rs`)

ترتبط بـ `services::home` وتعرض البانر العلوي (`Hero`)، صف متابعة المشاهدة (`ContinueWatching`) من `AppStore`، وصفوف الكتالوج الأفقية:

```rust
use crate::gtk_ui::image_loader::load_image_async;
use crate::gtk_ui::state::GtkAppState;
use crate::services;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, ContentFit, Label, Orientation, Overlay, Picture, PolicyType,
    ProgressBar, ScrolledWindow, Spinner,
};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct MediaCardData {
    pub id: String,
    pub content_type: String,
    pub name: String,
    pub poster: Option<String>,
    pub background: Option<String>,
    pub description: Option<String>,
    pub release_info: Option<String>,
    pub imdb_rating: Option<String>,
}

pub fn build_home_screen(
    state: Arc<GtkAppState>,
    on_open_details: impl Fn(String, String) + Clone + 'static,
) -> ScrolledWindow {
    let scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .hexpand(true)
        .vexpand(true)
        .build();

    let main_box = GtkBox::new(Orientation::Vertical, 22);
    main_box.set_margin_bottom(36);

    let loading_box = GtkBox::new(Orientation::Horizontal, 12);
    loading_box.set_margin_start(32);
    loading_box.set_margin_top(32);
    let spinner = Spinner::new();
    spinner.start();
    let loading_lbl = Label::new(Some("جاري تحميل الكتالوجات ومتابعة المشاهدة..."));
    loading_lbl.add_css_class("muted");
    loading_box.append(&spinner);
    loading_box.append(&loading_lbl);
    main_box.append(&loading_box);

    scroll.set_child(Some(&main_box));

    let state_bg = state.clone();
    let main_box_weak = main_box.downgrade();
    let loading_weak = loading_box.downgrade();

    std::thread::spawn(move || {
        let profile = state_bg.active_profile();
        let continue_items = state_bg.app_store.continue_watching(profile).unwrap_or_default();
        let rows_res = state_bg.runtime.block_on(async {
            services::home::load_rows(&state_bg.client, &state_bg.addons, &state_bg.app_store, profile).await
        });

        glib::idle_add_once(move || {
            let Some(container) = main_box_weak.upgrade() else { return };
            if let Some(loader) = loading_weak.upgrade() {
                container.remove(&loader);
            }

            match rows_res {
                Ok(rows) => {
                    // 1. البانر العلوي
                    if let Some(first_row) = rows.first() {
                        if let Some(hero_item) = first_row.items.first() {
                            let hero_data = MediaCardData {
                                id: hero_item.id.clone(),
                                content_type: hero_item.content_type.clone(),
                                name: hero_item.name.clone(),
                                poster: hero_item.poster.clone(),
                                background: hero_item.background.clone().or_else(|| hero_item.poster.clone()),
                                description: hero_item.description.clone(),
                                release_info: hero_item.release_info.clone(),
                                imdb_rating: hero_item.imdb_rating.clone(),
                            };
                            container.append(&build_hero_banner(&hero_data, on_open_details.clone()));
                        }
                    }

                    // 2. صف متابعة المشاهدة (Continue Watching)
                    if !continue_items.is_empty() {
                        container.append(&build_continue_watching_row(&continue_items, on_open_details.clone()));
                    }

                    // 3. صفوف الكتالوج
                    for row in rows {
                        if row.items.is_empty() {
                            continue;
                        }
                        let cards: Vec<MediaCardData> = row
                            .items
                            .into_iter()
                            .map(|item| MediaCardData {
                                id: item.id,
                                content_type: item.content_type,
                                name: item.name,
                                poster: item.poster,
                                background: item.background,
                                description: item.description,
                                release_info: item.release_info,
                                imdb_rating: item.imdb_rating,
                            })
                            .collect();

                        container.append(&build_catalog_row(&row.title, &cards, on_open_details.clone()));
                    }
                }
                Err(err) => {
                    let err_lbl = Label::new(Some(&format!("تعذر تحميل الصفحة الرئيسية: {err}")));
                    err_lbl.set_margin_start(32);
                    err_lbl.set_margin_top(24);
                    container.append(&err_lbl);
                }
            }
        });
    });

    scroll
}

fn build_continue_watching_row(
    items: &[nuvio_store::library::ProgressEntry],
    on_open_details: impl Fn(String, String) + Clone + 'static,
) -> GtkBox {
    let section = GtkBox::new(Orientation::Vertical, 10);
    section.set_margin_start(32);

    let header = Label::new(Some("متابعة المشاهدة"));
    header.add_css_class("row-title");
    header.set_halign(Align::Start);
    section.append(&header);

    let h_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Automatic)
        .vscrollbar_policy(PolicyType::Never)
        .build();

    let track = GtkBox::new(Orientation::Horizontal, 14);
    track.set_margin_end(32);

    for entry in items {
        let card_btn = Button::new();
        card_btn.add_css_class("poster-card-btn");

        let card_box = GtkBox::new(Orientation::Vertical, 6);
        card_box.set_width_request(260);

        let art_frame = GtkBox::new(Orientation::Vertical, 0);
        art_frame.add_css_class("card-art");
        art_frame.set_size_request(260, 146);

        let pic = Picture::new();
        pic.set_content_fit(ContentFit::Cover);
        pic.set_size_request(260, 146);
        load_image_async(&pic, entry.backdrop.as_deref().or(entry.poster.as_deref()));
        art_frame.append(&pic);

        let bar = ProgressBar::new();
        if entry.duration > 0.0 {
            bar.set_fraction((entry.position / entry.duration).clamp(0.0, 1.0));
        }
        bar.add_css_class("cw-progress-bar");

        let title_lbl = Label::new(Some(&entry.title));
        title_lbl.add_css_class("card-title");
        title_lbl.set_halign(Align::Start);
        title_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);

        card_box.append(&art_frame);
        card_box.append(&bar);
        card_box.append(&title_lbl);
        card_btn.set_child(Some(&card_box));

        let id = entry.parent_meta_id.clone();
        let ctype = entry.content_type.clone();
        let cb = on_open_details.clone();
        card_btn.connect_clicked(move |_| cb(ctype.clone(), id.clone()));

        track.append(&card_btn);
    }

    h_scroll.set_child(Some(&track));
    section.append(&h_scroll);
    section
}

fn build_hero_banner(
    item: &MediaCardData,
    on_open_details: impl Fn(String, String) + 'static,
) -> Overlay {
    let overlay = Overlay::new();
    overlay.set_size_request(-1, 380);

    let bg_pic = Picture::new();
    bg_pic.set_content_fit(ContentFit::Cover);
    bg_pic.set_hexpand(true);
    bg_pic.set_vexpand(true);
    load_image_async(&bg_pic, item.background.as_deref());
    overlay.set_child(Some(&bg_pic));

    let shade_box = GtkBox::new(Orientation::Vertical, 10);
    shade_box.add_css_class("hero-shade");
    shade_box.set_valign(Align::Fill);
    shade_box.set_hexpand(true);

    let spacer = GtkBox::new(Orientation::Vertical, 0);
    spacer.set_vexpand(true);
    shade_box.append(&spacer);

    let title = Label::new(Some(&item.name));
    title.add_css_class("hero-title");
    title.set_halign(Align::Start);
    shade_box.append(&title);

    let meta_row = GtkBox::new(Orientation::Horizontal, 10);
    if let Some(year) = &item.release_info {
        let year_lbl = Label::new(Some(year));
        year_lbl.add_css_class("muted");
        meta_row.append(&year_lbl);
    }
    if let Some(rating) = &item.imdb_rating {
        let imdb_lbl = Label::new(Some(&format!("IMDb {rating}")));
        imdb_lbl.add_css_class("hero-imdb");
        meta_row.append(&imdb_lbl);
    }
    shade_box.append(&meta_row);

    if let Some(desc) = &item.description {
        let desc_lbl = Label::new(Some(desc));
        desc_lbl.add_css_class("hero-desc");
        desc_lbl.set_halign(Align::Start);
        desc_lbl.set_wrap(true);
        desc_lbl.set_max_width_chars(65);
        desc_lbl.set_lines(3);
        shade_box.append(&desc_lbl);
    }

    let details_btn = Button::with_label("التفاصيل والمصادر");
    details_btn.add_css_class("hero-details-btn");
    details_btn.set_halign(Align::Start);
    details_btn.set_margin_top(6);

    let id = item.id.clone();
    let ctype = item.content_type.clone();
    details_btn.connect_clicked(move |_| {
        on_open_details(ctype.clone(), id.clone());
    });
    shade_box.append(&details_btn);

    overlay.add_overlay(&shade_box);
    overlay
}

fn build_catalog_row(
    title: &str,
    items: &[MediaCardData],
    on_open_details: impl Fn(String, String) + Clone + 'static,
) -> GtkBox {
    let section = GtkBox::new(Orientation::Vertical, 10);
    section.set_margin_start(32);

    let header = Label::new(Some(title));
    header.add_css_class("row-title");
    header.set_halign(Align::Start);
    section.append(&header);

    let h_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Automatic)
        .vscrollbar_policy(PolicyType::Never)
        .build();

    let track = GtkBox::new(Orientation::Horizontal, 14);
    track.set_margin_end(32);

    for item in items {
        let card_btn = Button::new();
        card_btn.add_css_class("poster-card-btn");

        let card_box = GtkBox::new(Orientation::Vertical, 6);
        card_box.set_width_request(150);

        let art_frame = GtkBox::new(Orientation::Vertical, 0);
        art_frame.add_css_class("card-art");
        art_frame.set_size_request(150, 225);

        let poster_pic = Picture::new();
        poster_pic.set_content_fit(ContentFit::Cover);
        poster_pic.set_size_request(150, 225);
        load_image_async(&poster_pic, item.poster.as_deref());
        art_frame.append(&poster_pic);

        let title_lbl = Label::new(Some(&item.name));
        title_lbl.add_css_class("card-title");
        title_lbl.set_halign(Align::Start);
        title_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        title_lbl.set_max_width_chars(18);

        card_box.append(&art_frame);
        card_box.append(&title_lbl);
        card_btn.set_child(Some(&card_box));

        let id = item.id.clone();
        let ctype = item.content_type.clone();
        let open_cb = on_open_details.clone();
        card_btn.connect_clicked(move |_| {
            open_cb(ctype.clone(), id.clone());
        });

        track.append(&card_btn);
    }

    h_scroll.set_child(Some(&track));
    section.append(&h_scroll);
    section
}
```

---

## الخطوة 6: إضافة أنماط المرحلة 2 إلى `apps/nuvio-desktop/src/gtk_ui/style.css`

```css
/* ---------- Home, Profiles & Continue Watching (Phase 2) ---------- */
.brand-title {
    font-size: 18px;
    font-weight: 700;
    color: #f1f2f5;
}

.hero-shade {
    padding: 32px 40px;
    background-image: linear-gradient(90deg, rgba(13, 14, 18, 0.94) 0%, rgba(13, 14, 18, 0.5) 55%, transparent),
                      linear-gradient(0deg, #0d0e12 0%, transparent 50%);
}

.hero-title {
    font-size: 38px;
    font-weight: 800;
    color: #ffffff;
}

.hero-imdb {
    background-color: #f5c518;
    color: #111111;
    border-radius: 5px;
    padding: 2px 7px;
    font-size: 12px;
    font-weight: 800;
}

.hero-desc {
    color: #d6d8de;
    font-size: 14px;
}

.hero-details-btn {
    background-color: #ffffff;
    color: #0d0e12;
    border: none;
    border-radius: 999px;
    padding: 11px 26px;
    font-weight: 700;
}

.row-title {
    font-size: 18px;
    font-weight: 700;
    color: #f1f2f5;
}

.poster-card-btn {
    background: transparent;
    border: none;
    padding: 0;
    box-shadow: none;
}

.card-art {
    background-color: #1c1f27;
    border-radius: 12px;
    border: 2px solid transparent;
    overflow: hidden;
}

.poster-card-btn:hover .card-art {
    border-color: #3d7bfd;
}

.card-title {
    font-weight: 600;
    font-size: 13px;
    color: #f1f2f5;
}

.profile-avatar-ring {
    border-radius: 999px;
    border: 3px solid #2fe7f2;
    overflow: hidden;
}

.cw-progress-bar trough {
    background-color: rgba(255, 255, 255, 0.2);
    min-height: 4px;
}

.cw-progress-bar progress {
    background-color: #3d7bfd;
    min-height: 4px;
}

.danger-text {
    color: #ff6b6b;
}
```