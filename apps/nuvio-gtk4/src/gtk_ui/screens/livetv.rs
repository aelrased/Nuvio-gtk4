//! Live TV: channels from the installed addons (and M3U), with search and category filters.

use crate::gtk_ui::i18n::t;
use crate::gtk_ui::artwork::ArtworkWidget;
use crate::gtk_ui::image_loader;
use crate::gtk_ui::preview_player::PreviewPlayer;
use crate::gtk_ui::util::run_blocking;
use crate::gtk_ui::xtream::{self, Portal, Section, VodItem};
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, ContentFit, Entry, FlowBox, FlowBoxChild, Label, ListItem,
    ListView, Orientation, Popover, PolicyType, ScrolledWindow, SearchEntry,
    NoSelection, SignalListItemFactory, Window,
};
use nuvio_app::services::livetv::Channel;
use nuvio_app::AppCore;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChannelSort {
    Portal,
    Az,
    Za,
}
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

pub struct LiveTvScreen {
    pub root: GtkBox,
    header: GtkBox,
    body: GtkBox,
    sidebar_root: Rc<RefCell<Option<GtkBox>>>,
    heading: Label,
    portal_meta: Label,
    core: Arc<AppCore>,
    on_play: Rc<dyn Fn(Channel)>,
    channel_store: gio::ListStore,
    channel_view: gtk4::ListView,
    list_scroll: ScrolledWindow,
    matches_scroll: ScrolledWindow,
    matches_box: GtkBox,
    matches_button: Button,
    matches_loaded: RefCell<bool>,
    matches_shown: RefCell<bool>,
    search: SearchEntry,
    categories: GtkBox,
    channels: RefCell<Vec<Channel>>,
    suppress_selection: Cell<bool>,
    category: RefCell<Option<String>>,
    chip_buttons: RefCell<Vec<(Option<String>, Button)>>,
    favorites: RefCell<HashSet<String>>,
    current: RefCell<Option<String>>,
    current_channel: RefCell<Option<Channel>>,
    categories_data: RefCell<Vec<(String, usize)>>,
    cat_az: Cell<bool>,
    channel_sort: RefCell<ChannelSort>,
    cat_count: Label,
    category_search: SearchEntry,
    list_title: Label,
    preview_info: GtkBox,
    preview_card: GtkBox,
    preview_player: PreviewPlayer,
    categories_card: GtkBox,
    channels_card: GtkBox,
    series_details: Cell<bool>,
    vod_grid: FlowBox,
    vod_scroll: ScrolledWindow,
    section: RefCell<Section>,
    section_tabs: GtkBox,
    section_buttons: RefCell<Vec<(Section, Button)>>,
    portals: RefCell<Vec<Portal>>,
    vod_categories: RefCell<Vec<xtream::Category>>,
    vod_category: RefCell<Option<String>>,
    vod_items: RefCell<Vec<VodItem>>,
    epg_box: GtkBox,
    epg_scroll: ScrolledWindow,
    guide_titles: RefCell<std::collections::HashMap<String, String>>,
    epg_generation: Cell<u64>,
    loaded: Cell<bool>,
    status: Label,
}

impl LiveTvScreen {
    pub fn new(
        core: Arc<AppCore>,
        on_play: Rc<dyn Fn(Channel)>,
        sidebar_root: Rc<RefCell<Option<GtkBox>>>,
    ) -> Rc<Self> {
        let root = GtkBox::new(Orientation::Vertical, 0);
        root.set_direction(crate::gtk_ui::i18n::text_direction());

        let header = GtkBox::new(Orientation::Horizontal, 10);
        header.set_margin_top(20);
        header.set_margin_start(32);
        header.set_margin_end(32);
        let heading = Label::new(Some(&t("البث المباشر")));
        heading.add_css_class("screen-title");
        heading.set_xalign(crate::gtk_ui::i18n::start_align());
        heading.set_halign(Align::Fill);
        let portal_meta = Label::new(Some(""));
        portal_meta.add_css_class("muted");
        portal_meta.add_css_class("small");
        portal_meta.set_xalign(crate::gtk_ui::i18n::start_align());
        portal_meta.set_halign(Align::Fill);
        let search = SearchEntry::new();
        search.set_placeholder_text(Some(&t("ابحث عن قناة…")));
        search.set_hexpand(true);
        let add_m3u = Button::with_label(&t("إضافة مصدر"));
        add_m3u.add_css_class("secondary");
        let matches_button = Button::with_label(&t("المباريات"));
        matches_button.add_css_class("secondary");
        let section_tabs = GtkBox::new(Orientation::Horizontal, 4);
        section_tabs.set_direction(crate::gtk_ui::i18n::text_direction());
        section_tabs.add_css_class("section-tabs");
        // Equal-width tabs, and the switcher comes first in the header.
        section_tabs.set_homogeneous(true);
        header.append(&section_tabs);
        header.append(&matches_button);
        header.append(&add_m3u);
        header.append(&search);
        let title_box = GtkBox::new(Orientation::Vertical, 0);
        title_box.set_width_request(210);
        title_box.append(&heading);
        title_box.append(&portal_meta);
        header.append(&title_box);
        root.append(&header);

        let status = Label::new(Some(&t("جارٍ تحميل القنوات…")));
        status.add_css_class("muted");
        status.set_xalign(crate::gtk_ui::i18n::start_align());
        status.set_halign(Align::End);

        // Three panes, like VyseTV: categories | channels | picture + guide.
        let body = GtkBox::new(Orientation::Horizontal, 14);
        body.set_direction(crate::gtk_ui::i18n::text_direction());
        body.set_vexpand(true);
        body.set_margin_start(16);
        body.set_margin_end(16);
        body.set_margin_bottom(16);

        // ---- Categories ----
        let categories_card = GtkBox::new(Orientation::Vertical, 8);
        categories_card.add_css_class("live-pane");
        categories_card.set_direction(crate::gtk_ui::i18n::text_direction());
        categories_card.set_hexpand(false);
        categories_card.set_size_request(240, -1);
        let cat_header = GtkBox::new(Orientation::Horizontal, 8);
        cat_header.set_direction(crate::gtk_ui::i18n::text_direction());
        cat_header.set_margin_start(12);
        cat_header.set_margin_end(12);
        cat_header.set_margin_top(12);
        let cat_title = Label::new(Some(&t("التصنيفات")));
        cat_title.add_css_class("pane-title");
        cat_title.set_xalign(crate::gtk_ui::i18n::start_align());
        cat_title.set_halign(Align::Fill);
        cat_title.set_hexpand(true);
        cat_header.append(&cat_title);
        let cat_az_btn = Button::with_label("A–Z");
        cat_az_btn.add_css_class("secondary");
        cat_az_btn.set_tooltip_text(Some(&t("ترتيب التصنيفات أبجدياً")));
        cat_header.append(&cat_az_btn);
        let cat_count = Label::new(Some(""));
        cat_count.add_css_class("muted");
        cat_count.add_css_class("small");
        cat_header.append(&cat_count);
        categories_card.append(&cat_header);
        let category_search = SearchEntry::new();
        category_search.set_placeholder_text(Some(&t("ابحث في التصنيفات")));
        category_search.add_css_class("pane-search");
        category_search.set_margin_start(8);
        category_search.set_margin_end(8);
        categories_card.append(&category_search);
        let categories = GtkBox::new(Orientation::Vertical, 2);
        categories.set_direction(crate::gtk_ui::i18n::text_direction());
        categories.set_margin_top(2);
        categories.set_margin_bottom(12);
        categories.set_margin_start(6);
        categories.set_margin_end(6);
        let categories_scroll = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .vexpand(true)
            .child(&categories)
            .build();
        categories_card.append(&categories_scroll);
        body.append(&categories_card);

        // ---- Channels ----
        let channels_card = GtkBox::new(Orientation::Vertical, 8);
        channels_card.add_css_class("live-pane");
        channels_card.set_direction(crate::gtk_ui::i18n::text_direction());
        channels_card.set_hexpand(false);
        channels_card.set_size_request(340, -1);
        let list_header = GtkBox::new(Orientation::Horizontal, 8);
        list_header.set_direction(crate::gtk_ui::i18n::text_direction());
        let list_title = Label::new(Some(&t("كل القنوات")));
        list_title.add_css_class("pane-title");
        list_title.set_xalign(crate::gtk_ui::i18n::start_align());
        list_title.set_halign(Align::Fill);
        list_title.set_hexpand(true);
        list_header.append(&list_title);
        let sort_btn = Button::from_icon_name("view-list-symbolic");
        sort_btn.add_css_class("secondary");
        sort_btn.set_tooltip_text(Some(&t("ترتيب القنوات")));
        let sort_popover = Popover::new();
        sort_popover.add_css_class("player-popover");
        sort_popover.set_parent(&sort_btn);
        let sort_box = GtkBox::new(Orientation::Vertical, 2);
        let mut sort_buttons = Vec::new();
        for label in [t("ترتيب البوابة"), t("أ إلى ي"), t("ي إلى أ")] {
            let button = Button::with_label(&label);
            button.add_css_class("track-row");
            sort_box.append(&button);
            sort_buttons.push(button);
        }
        sort_popover.set_child(Some(&sort_box));
        {
            let popover = sort_popover.clone();
            sort_btn.connect_clicked(move |_| popover.popup());
        }
        list_header.append(&sort_btn);
        list_header.append(&status);
        list_header.set_margin_start(12);
        list_header.set_margin_end(12);
        list_header.set_margin_top(12);
        channels_card.append(&list_header);
        // Virtualized channel list: 28k channels become a handful of widgets on screen.
        let channel_store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let screen_slot: Rc<RefCell<Option<Rc<LiveTvScreen>>>> = Rc::new(RefCell::new(None));
        // Rows are selected by our own buttons; NoSelection avoids GTK's second highlight.
        let selection = NoSelection::new(Some(channel_store.clone()));
        let factory = SignalListItemFactory::new();
        factory.connect_setup(|_, item| {
            let Some(item) = item.downcast_ref::<ListItem>() else { return };
            let row = GtkBox::new(Orientation::Horizontal, 4);
            row.set_direction(crate::gtk_ui::i18n::text_direction());
            row.add_css_class("channel-row");
            item.set_child(Some(&row));
        });
        factory.connect_bind({
            let slot = screen_slot.clone();
            move |_, item| {
                let Some(item) = item.downcast_ref::<ListItem>() else { return };
                let Some(object) = item.item().and_then(|value| value.downcast::<glib::BoxedAnyObject>().ok()) else { return };
                let channel = object.borrow::<Channel>().clone();
                let Some(row) = item.child().and_then(|value| value.downcast::<GtkBox>().ok()) else { return };
                while let Some(widget) = row.first_child() {
                    row.remove(&widget);
                }
                // Rows are recycled; clear the previous channel's highlight before reusing one.
                row.remove_css_class("active");
                let screen = slot.borrow().clone();
                if screen.as_ref().is_some_and(|screen| {
                    screen.current.borrow().as_deref() == Some(channel.key.as_str())
                }) {
                    row.add_css_class("active");
                }
                let main = Button::new();
                main.add_css_class("channel-main");
                main.set_hexpand(true);
                let line = GtkBox::new(Orientation::Horizontal, 12);
                line.set_direction(crate::gtk_ui::i18n::text_direction());
                let logo = gtk4::Picture::new();
                logo.set_content_fit(ContentFit::Contain);
                logo.set_size_request(crate::gtk_ui::px(64), crate::gtk_ui::px(44));
                logo.add_css_class("channel-logo");
                if let Some(url) = channel.logo.as_deref().filter(|url| !url.trim().is_empty()) {
                    image_loader::load_image_async(&logo, Some(url));
                }
                line.append(&logo);
                let text = GtkBox::new(Orientation::Vertical, 1);
                text.set_direction(crate::gtk_ui::i18n::text_direction());
                text.set_hexpand(true);
                let name = Label::new(Some(&channel.name));
                name.add_css_class("channel-name");
                name.set_xalign(crate::gtk_ui::i18n::start_align());
                name.set_halign(Align::Fill);
                name.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                let guide = screen
                    .as_ref()
                    .and_then(|screen| screen.guide_titles.borrow().get(&channel.key).cloned())
                    .unwrap_or_else(|| t("لا يوجد دليل"));
                let addon = Label::new(Some(&guide));
                addon.add_css_class("muted");
                addon.add_css_class("small");
                addon.set_xalign(crate::gtk_ui::i18n::start_align());
                addon.set_halign(Align::Fill);
                text.append(&name);
                text.append(&addon);
                line.append(&text);
                main.set_child(Some(&line));
                if let Some(screen) = screen.as_ref() {
                    let channel_click = channel.clone();
                    let screen_click = screen.clone();
                    main.connect_clicked(move |_| {
                        // Play in the small pane; the full player is a separate action below.
                        screen_click.select_channel(&channel_click);
                    });
                }
                let star = Button::with_label(if screen.as_ref().is_some_and(|screen| screen.favorites.borrow().contains(&channel.key)) { "★" } else { "☆" });
                star.add_css_class("channel-fav");
                if let Some(screen) = screen {
                    let key = channel.key.clone();
                    let slot_for_star = slot.clone();
                    star.connect_clicked(move |_| {
                        if let Some(screen) = slot_for_star.borrow().as_ref() {
                            screen.toggle_favorite_channel(&key);
                        }
                    });
                }
                row.append(&main);
                row.append(&star);
            }
        });
        factory.connect_unbind(|_, item| {
            let Some(item) = item.downcast_ref::<ListItem>() else { return };
            let Some(row) = item.child().and_then(|value| value.downcast::<GtkBox>().ok()) else { return };
            row.remove_css_class("active");
            while let Some(child) = row.first_child() {
                let next = child.next_sibling();
                row.remove(&child);
                drop(next);
            }
        });
        let channel_view = ListView::new(Some(selection), Some(factory));
        channel_view.add_css_class("channel-list-view");
        let list_scroll = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .hexpand(true)
            .vexpand(true)
            .child(&channel_view)
            .build();
        channels_card.append(&list_scroll);

        let vod_grid = FlowBox::new();
        vod_grid.set_direction(crate::gtk_ui::i18n::text_direction());
        vod_grid.set_selection_mode(gtk4::SelectionMode::None);
        vod_grid.set_max_children_per_line(6);
        vod_grid.set_homogeneous(false);
        vod_grid.set_valign(Align::Start);
        vod_grid.set_row_spacing(16);
        vod_grid.set_column_spacing(12);
        vod_grid.set_margin_start(10);
        vod_grid.set_margin_end(10);
        vod_grid.set_margin_bottom(10);
        vod_grid.set_halign(Align::Start);
        let vod_scroll = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .hexpand(true)
            .vexpand(true)
            .child(&vod_grid)
            .build();
        channels_card.append(&vod_scroll);
        vod_scroll.set_visible(false);
        let matches_box = GtkBox::new(Orientation::Vertical, 8);
        matches_box.set_direction(crate::gtk_ui::i18n::text_direction());
        matches_box.set_margin_start(10);
        matches_box.set_margin_end(10);
        matches_box.set_margin_bottom(12);
        let matches_scroll = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .vexpand(true)
            .child(&matches_box)
            .build();
        matches_scroll.set_visible(false);
        channels_card.append(&matches_scroll);
        body.append(&channels_card);

        // ---- Picture + guide ----
        let preview_card = GtkBox::new(Orientation::Vertical, 8);
        preview_card.add_css_class("live-pane");
        preview_card.set_direction(crate::gtk_ui::i18n::text_direction());
        preview_card.set_hexpand(true);
        preview_card.set_size_request(560, -1);
        // The small player: a channel plays here as soon as it is selected. Clicking the picture
        // (or its fullscreen button) fullscreens the video in its own window.
        let preview_player = PreviewPlayer::new(core.clone(), {
            let slot = screen_slot.clone();
            move |expanded| {
                if let Some(screen) = slot.borrow().as_ref() {
                    screen.apply_expand(expanded);
                }
            }
        });
        preview_card.prepend(&preview_player.root);
        let preview_info = GtkBox::new(Orientation::Vertical, 8);
        preview_info.set_direction(crate::gtk_ui::i18n::text_direction());
        preview_info.add_css_class("preview-info");
        preview_info.set_margin_top(12);
        preview_info.set_margin_start(14);
        preview_info.set_margin_end(14);
        let hint = Label::new(Some(&t("اختر قناة لعرضها هنا.")));
        hint.add_css_class("muted");
        hint.set_wrap(true);
        hint.set_xalign(crate::gtk_ui::i18n::start_align());
        hint.set_halign(Align::Fill);
        preview_info.append(&hint);
        preview_card.append(&preview_info);
        let epg_box = GtkBox::new(Orientation::Vertical, 6);
        epg_box.set_direction(crate::gtk_ui::i18n::text_direction());
        epg_box.set_margin_top(4);
        epg_box.set_margin_bottom(12);
        epg_box.set_margin_start(12);
        epg_box.set_margin_end(12);
        let epg_hint = Label::new(Some(&t("اختر قناة لعرض دليل البرامج.")));
        epg_hint.add_css_class("muted");
        epg_hint.set_wrap(true);
        epg_hint.set_xalign(crate::gtk_ui::i18n::start_align());
        epg_hint.set_halign(Align::Fill);
        epg_box.append(&epg_hint);
        let epg_scroll = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .vexpand(true)
            .child(&epg_box)
            .build();
        preview_card.append(&epg_scroll);
        body.append(&preview_card);
        root.append(&body);

        let favorites = core
            .app_store
            .live_tv_favorites()
            .ok()
            .and_then(|mut map| map.remove(&core.active_profile()))
            .unwrap_or_default()
            .into_iter()
            .collect::<HashSet<_>>();

        let screen = Rc::new(Self {
            root: root.clone(),
            header: header.clone(),
            body: body.clone(),
            sidebar_root,
            heading: heading.clone(),
            portal_meta: portal_meta.clone(),
            core: core.clone(),
            on_play,
            channel_store: channel_store.clone(),
            channel_view: channel_view.clone(),
            list_scroll,
            matches_scroll,
            matches_box,
            matches_button: matches_button.clone(),
            matches_loaded: RefCell::new(false),
            matches_shown: RefCell::new(false),
            search: search.clone(),
            categories,
            channels: RefCell::new(Vec::new()),
            suppress_selection: Cell::new(false),
            category: RefCell::new(None),
            chip_buttons: RefCell::new(Vec::new()),
            favorites: RefCell::new(favorites),
            current: RefCell::new(None),
            current_channel: RefCell::new(None),
            categories_data: RefCell::new(Vec::new()),
            cat_az: Cell::new(false),
            channel_sort: RefCell::new(ChannelSort::Portal),
            cat_count,
            category_search: category_search.clone(),
            list_title,
            preview_info,
            preview_card: preview_card.clone(),
            preview_player,
            categories_card: categories_card.clone(),
            channels_card: channels_card.clone(),
            series_details: Cell::new(false),
            vod_grid,
            vod_scroll: vod_scroll.clone(),
            section: RefCell::new(Section::Live),
            section_tabs: section_tabs.clone(),
            section_buttons: RefCell::new(Vec::new()),
            portals: RefCell::new(xtream::load_portals(&core)),
            vod_categories: RefCell::new(Vec::new()),
            vod_category: RefCell::new(None),
            vod_items: RefCell::new(Vec::new()),
            epg_box,
            epg_scroll: epg_scroll.clone(),
            guide_titles: RefCell::new(std::collections::HashMap::new()),
            epg_generation: Cell::new(0),
            loaded: Cell::new(false),
            status,
        });
        *screen_slot.borrow_mut() = Some(screen.clone());
        {
            let screen = screen.clone();
            search.connect_search_changed(move |_| {
                if *screen.section.borrow() == Section::Live {
                    screen.render_list();
                } else {
                    screen.render_vod();
                }
            });
        }
        {
            let screen = screen.clone();
            category_search.connect_search_changed(move |_| {
                if *screen.section.borrow() == Section::Live {
                    let categories = screen.categories_data.borrow().clone();
                    screen.build_categories(&categories);
                } else {
                    let categories = screen.vod_categories.borrow().clone();
                    screen.build_vod_categories(&categories);
                }
            });
        }
        {
            let screen = screen.clone();
            add_m3u.connect_clicked(move |_| screen.portal_dialog());
        }
        {
            let screen = screen.clone();
            matches_button.connect_clicked(move |_| screen.toggle_matches());
        }
        {
            let screen = screen.clone();
            let button = cat_az_btn.clone();
            cat_az_btn.connect_clicked(move |_| {
                let next = !screen.cat_az.get();
                screen.cat_az.set(next);
                button.set_label(&(if next { t("مرتب") } else { t("A–Z") }));
                if *screen.section.borrow() == Section::Live {
                    let categories = screen.categories_data.borrow().clone();
                    screen.build_categories(&categories);
                } else {
                    let categories = screen.vod_categories.borrow().clone();
                    screen.build_vod_categories(&categories);
                }
            });
        }
        for (button, order) in sort_buttons
            .into_iter()
            .zip([ChannelSort::Portal, ChannelSort::Az, ChannelSort::Za])
        {
            let screen = screen.clone();
            let popover = sort_popover.clone();
            button.connect_clicked(move |_| {
                *screen.channel_sort.borrow_mut() = order;
                screen.render_list();
                popover.popdown();
            });
        }
        for (section, label) in [
            (Section::Live, t("البث")),
            (Section::Movies, t("أفلام")),
            (Section::Series, t("مسلسلات")),
        ] {
            let chip = Button::with_label(&label);
            chip.add_css_class("chip");
            if section == Section::Live {
                chip.add_css_class("active");
            }
            {
                let screen = screen.clone();
                let section = section.clone();
                chip.connect_clicked(move |_| screen.set_section(section.clone()));
            }
            screen.section_tabs.append(&chip);
            screen.section_buttons.borrow_mut().push((section, chip));
        }
        screen
    }

    pub fn show_section(self: &Rc<Self>, section: Section) {
        self.set_section(section);
    }

    pub fn open_matches(self: &Rc<Self>) {
        self.toggle_matches();
    }

    /// One player only: hide every sibling and fullscreen the window so the small player fills it.
    fn apply_expand(&self, expanded: bool) {
        self.header.set_visible(!expanded);
        if let Some(sidebar) = self.sidebar_root.borrow().as_ref() {
            sidebar.set_visible(!expanded);
        }
        self.categories_card.set_visible(!expanded);
        self.channels_card.set_visible(!expanded);
        self.preview_card.set_visible(true);
        // These two panes would otherwise eat the height and shrink the picture.
        self.preview_info.set_visible(!expanded);
        let guide = !expanded && *self.section.borrow() == Section::Live;
        // The scrolled window (not just its child) owns the vertical space.
        self.epg_scroll.set_visible(guide);
        self.epg_box.set_visible(guide);
        if let Some(window) = self
            .root
            .root()
            .and_then(|root| root.downcast::<gtk4::Window>().ok())
        {
            if expanded {
                window.fullscreen();
            } else {
                window.unfullscreen();
            }
        }
    }

    fn set_section(self: &Rc<Self>, section: Section) {
        self.series_details.set(false);
        self.preview_player.collapse();
        *self.section.borrow_mut() = section.clone();
        for (value, button) in self.section_buttons.borrow().iter() {
            if *value == section {
                button.add_css_class("active");
            } else {
                button.remove_css_class("active");
            }
        }
        self.category_search.set_text("");
        *self.category.borrow_mut() = None;
        *self.vod_category.borrow_mut() = None;
        *self.vod_items.borrow_mut() = Vec::new();
        if section == Section::Live {
            self.channels_card.set_hexpand(false);
            self.list_scroll.set_visible(true);
            self.vod_grid.set_visible(false);
            self.vod_scroll.set_visible(false);
            self.vod_grid.set_visible(true);
            self.matches_scroll.set_visible(false);
            self.preview_card.set_visible(true);
            self.preview_player.root.set_visible(true);
            self.epg_scroll.set_visible(true);
            self.epg_box.set_visible(true);
            let categories = self.categories_data.borrow().clone();
            self.build_categories(&categories);
            // "All" loads every channel (29k+) and freezes the UI. Open the first real group.
            let first = categories
                .first()
                .map(|(name, _)| name.clone())
                .or_else(|| Some(t("★ المفضلة")));
            *self.category.borrow_mut() = first;
            self.update_chip_states();
            self.render_list();
        } else {
            // With the preview hidden, let the poster grid take the remaining width.
            self.channels_card.set_hexpand(true);
            self.list_scroll.set_visible(false);
            self.matches_scroll.set_visible(false);
            self.vod_grid.set_visible(true);
            self.vod_scroll.set_visible(true);
            self.vod_grid.set_visible(true);
            self.preview_player.stop();
            // Let the poster grid use the whole window; the details pane comes back for a series.
            self.preview_card.set_visible(false);
            self.epg_scroll.set_visible(false);
            self.epg_box.set_visible(false);
            self.load_vod_categories(section);
        }
    }

    fn load_vod_categories(self: &Rc<Self>, section: Section) {
        clear_flow(&self.vod_grid);
        self.vod_categories.borrow_mut().clear();
        self.chip_buttons.borrow_mut().clear();
        clear_box(&self.categories);
        let Some(portal) = self.portals.borrow().first().cloned() else {
            self.list_title.set_text(&t("أضف سيرفر Xtream من «إضافة مصدر»"));
            return;
        };
        self.list_title.set_text(&match section {
            Section::Movies => t("الأفلام"),
            _ => t("المسلسلات"),
        });
        let core = self.core.clone();
        let screen = self.clone();
        let chosen = section.clone();
        run_blocking(
            "nuvio-xtream-categories",
            move || {
                core.runtime
                    .block_on(xtream::fetch_categories(&core.client, &portal, chosen))
            },
            move |result| match result {
                Ok(categories) => {
                    eprintln!("[gtk4] xtream categories: {} for {:?}", categories.len(), section);
                    *screen.vod_categories.borrow_mut() = categories.clone();
                    screen.build_vod_categories(&categories);
                    if let Some(first) = categories.first().cloned() {
                        *screen.vod_category.borrow_mut() = Some(first.id.clone());
                        screen.load_vod_items(section.clone(), first.id, first.name);
                    }
                }
                Err(error) => {
                    eprintln!("[gtk4] xtream categories: {error}");
                    screen
                        .list_title
                        .set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر تحميل التصنيفات: {}", &[format!("{}", error)]));
                }
            },
        );
    }

    fn build_vod_categories(self: &Rc<Self>, categories: &[xtream::Category]) {
        self.cat_count
            .set_text(&crate::gtk_ui::i18n::t_fmt("{} تصنيفاً", &[format!("{}", categories.len())]));
        clear_box(&self.categories);
        self.chip_buttons.borrow_mut().clear();
        let query = self.category_search.text().trim().to_lowercase();
        let selected = self.vod_category.borrow().clone();
        let mut sorted = categories.to_vec();
        if self.cat_az.get() {
            sorted.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        }
        for category in sorted.iter().filter(|category| {
            query.is_empty() || category.name.to_lowercase().contains(&query)
        }) {
            let button = Button::new();
            button.add_css_class("cat-item");
            let row = GtkBox::new(Orientation::Horizontal, 10);
            row.set_direction(crate::gtk_ui::i18n::text_direction());
            let name = Label::new(Some(&category.name));
            name.add_css_class("cat-name");
            name.set_hexpand(true);
            name.set_xalign(crate::gtk_ui::i18n::start_align());
            name.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            row.append(&name);
            button.set_child(Some(&row));
            if selected.as_deref() == Some(category.id.as_str()) {
                button.add_css_class("active");
            }
            self.chip_buttons
                .borrow_mut()
                .push((Some(category.id.clone()), button.clone()));
            {
                let screen = self.clone();
                let section = self.section.borrow().clone();
                let id = category.id.clone();
                let name = category.name.clone();
                button.connect_clicked(move |_| {
                    *screen.vod_category.borrow_mut() = Some(id.clone());
                    for (key, button) in screen.chip_buttons.borrow().iter() {
                        if key.as_deref() == Some(id.as_str()) {
                            button.add_css_class("active");
                        } else {
                            button.remove_css_class("active");
                        }
                    }
                    screen.load_vod_items(section.clone(), id.clone(), name.clone());
                });
            }
            self.categories.append(&button);
        }
    }

    fn load_vod_items(self: &Rc<Self>, section: Section, category_id: String, name: String) {
        self.series_details.set(false);
        self.preview_card.set_visible(false);
        self.list_title.set_text(&name);
        clear_flow(&self.vod_grid);
        let Some(portal) = self.portals.borrow().first().cloned() else {
            return;
        };
        let core = self.core.clone();
        let screen = self.clone();
        let chosen = section.clone();
        run_blocking(
            "nuvio-xtream-items",
            move || {
                core.runtime
                    .block_on(xtream::fetch_items(&core.client, &portal, chosen, &category_id))
            },
            move |result| match result {
                Ok(items) => {
                    eprintln!("[gtk4] xtream items: {}", items.len());
                    screen
                        .status
                        .set_text(&crate::gtk_ui::i18n::t_fmt("{} عنصراً", &[format!("{}", items.len())]));
                    screen
                        .portal_meta
                        .set_text(&crate::gtk_ui::i18n::t_fmt("{} عنصراً", &[format!("{}", items.len())]));
                    *screen.vod_items.borrow_mut() = items;
                    screen.render_vod();
                }
                Err(error) => {
                    eprintln!("[gtk4] xtream items: {error}");
                    screen
                        .list_title
                        .set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر تحميل العناصر: {}", &[format!("{}", error)]));
                }
            },
        );
    }

    fn render_vod(self: &Rc<Self>) {
        clear_flow(&self.vod_grid);
        let section = self.section.borrow().clone();
        let query = self.search.text().trim().to_lowercase();
        let items = self.vod_items.borrow().clone();
        let mut rendered = 0usize;
        for item in items
            .iter()
            .filter(|item| query.is_empty() || item.name.to_lowercase().contains(&query))
            .take(300)
        {
            let button = Button::new();
            button.add_css_class("poster-card-btn");
            let column = GtkBox::new(Orientation::Vertical, 0);
            column.set_direction(crate::gtk_ui::i18n::text_direction());
            let art = crate::gtk_ui::artwork::ArtworkWidget::new(
                crate::gtk_ui::px(150),
                crate::gtk_ui::px(225),
                12.0,
            );
            if let Some(url) = item.image.as_deref().filter(|url| !url.is_empty()) {
                let target = art.clone();
                image_loader::load_texture_async(url, move |texture| target.set_texture(texture));
            }
            column.append(&art);
            let title = Label::new(Some(&item.name));
            title.add_css_class("card-title");
            title.set_xalign(crate::gtk_ui::i18n::start_align());
            title.set_halign(Align::Fill);
            title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            title.set_max_width_chars(18);
            column.append(&title);
            button.set_child(Some(&column));
            {
                let screen = self.clone();
                let item = item.clone();
                let section = section.clone();
                button.connect_clicked(move |_| match section {
                    Section::Movies => screen.play_xtream(
                        item.url.clone(),
                        item.name.clone(),
                        item.image.clone(),
                    ),
                    _ => screen.show_series(item.clone()),
                });
            }
            let child = FlowBoxChild::new();
            child.set_child(Some(&button));
            child.set_focusable(false);
            self.vod_grid.insert(&child, -1);
            rendered += 1;
        }
        eprintln!(
            "[gtk4] vod cards rendered={} visible={}",
            rendered,
            self.vod_grid.is_visible()
        );
    }

    fn play_xtream(self: &Rc<Self>, url: String, name: String, logo: Option<String>) {
        let channel = Channel {
            key: format!("xtream-play:{url}"),
            meta_id: url.clone(),
            content_type: "movie".into(),
            name,
            logo,
            genres: Vec::new(),
            addon_name: "Xtream".into(),
            url: Some(url),
        };
        (self.on_play)(channel);
    }

    fn show_series(self: &Rc<Self>, item: VodItem) {
        self.preview_player.collapse();
        self.series_details.set(true);
        self.preview_card.set_visible(true);
        self.preview_player.root.set_visible(false);
        clear_box(&self.preview_info);
        let name = Label::new(Some(&item.name));
        name.add_css_class("preview-title");
        name.set_xalign(crate::gtk_ui::i18n::start_align());
        name.set_halign(Align::Fill);
        name.set_wrap(true);
        self.preview_info.append(&name);
        let loading = Label::new(Some(&t("جارٍ تحميل الحلقات…")));
        loading.add_css_class("muted");
        loading.set_xalign(crate::gtk_ui::i18n::start_align());
        loading.set_halign(Align::Fill);
        self.preview_info.append(&loading);
        let Some(portal) = self.portals.borrow().first().cloned() else {
            return;
        };
        let Some(series_id) = item.series_id.clone() else {
            return;
        };
        let core = self.core.clone();
        let screen = self.clone();
        run_blocking(
            "nuvio-xtream-episodes",
            move || {
                core.runtime
                    .block_on(xtream::fetch_episodes(&core.client, &portal, &series_id))
            },
            move |result| {
                clear_box(&screen.preview_info);
                let name = Label::new(Some(&item.name));
                name.add_css_class("preview-title");
                name.set_xalign(crate::gtk_ui::i18n::start_align());
                name.set_halign(Align::Fill);
                name.set_wrap(true);
                screen.preview_info.append(&name);
                match result {
                    Ok(episodes) if !episodes.is_empty() => {
                        let seasons: std::collections::BTreeMap<i64, Vec<xtream::Episode>> =
                            episodes.into_iter().fold(Default::default(), |mut map, episode| {
                                map.entry(episode.season).or_default().push(episode);
                                map
                            });
                        for (season, episodes) in seasons {
                            let heading = Label::new(Some(&if season == 0 {
                                t("حلقات خاصة")
                            } else {
                                crate::gtk_ui::i18n::t_fmt("الموسم {}", &[format!("{}", season)])
                            }));
                            heading.add_css_class("row-title");
                            heading.set_xalign(crate::gtk_ui::i18n::start_align());
                            heading.set_halign(Align::Fill);
                            screen.preview_info.append(&heading);
                            for episode in episodes {
                                let button = Button::with_label(&format!(
                                    "{:02} · {}",
                                    episode.episode, episode.title
                                ));
                                button.add_css_class("secondary");
                                button.set_halign(Align::Fill);
                                let screen2 = screen.clone();
                                button.connect_clicked(move |_| {
                                    screen2.play_xtream(
                                        episode.url.clone(),
                                        episode.title.clone(),
                                        None,
                                    );
                                });
                                screen.preview_info.append(&button);
                            }
                        }
                    }
                    Ok(_) => {
                        let empty = Label::new(Some(&t("لا حلقات لهذا المسلسل.")));
                        empty.add_css_class("muted");
                        empty.set_xalign(crate::gtk_ui::i18n::start_align());
                        empty.set_halign(Align::Fill);
                        screen.preview_info.append(&empty);
                    }
                    Err(error) => {
                        let error = Label::new(Some(&crate::gtk_ui::i18n::t_fmt("تعذّر تحميل الحلقات: {}", &[format!("{}", error)])));
                        error.add_css_class("muted");
                        error.set_xalign(crate::gtk_ui::i18n::start_align());
                        error.set_halign(Align::Fill);
                        error.set_wrap(true);
                        screen.preview_info.append(&error);
                    }
                }
            },
        );
    }

    /// Loads the channel list the first time the tab is opened (not at app start).
    pub fn ensure_loaded(self: &Rc<Self>) {
        if self.loaded.replace(true) {
            return;
        }
        // Favorites are per profile.
        *self.favorites.borrow_mut() = self
            .core
            .app_store
            .live_tv_favorites()
            .ok()
            .and_then(|mut map| map.remove(&self.core.active_profile()))
            .unwrap_or_default()
            .into_iter()
            .collect();
        self.load(self.core.clone());
    }

    pub fn invalidate(&self) {
        self.loaded.set(false);
    }

    /// Kill the inline player when the Live TV page is left, so its audio stops too.
    pub fn stop_preview(&self) {
        self.preview_player.stop();
    }

    fn load(self: &Rc<Self>, core: Arc<AppCore>) {
        let screen = self.clone();
        run_blocking(
            "nuvio-livetv",
            move || {
                let manifests = core
                    .runtime
                    .block_on(core.addons.loaded())
                    .map(|loaded| loaded.manifests.clone())
                    .unwrap_or_default();
                let mut list = core
                    .runtime
                    .block_on(nuvio_app::services::livetv::load(&core.client, &manifests));
                // Saved M3U playlists come after the addon channels.
                let saved: Vec<(String, String)> = core
                    .app_store
                    .read("gtk-m3u-playlists")
                    .ok()
                    .flatten()
                    .unwrap_or_default();
                let mut playlist_channels = 0usize;
                for (name, url) in saved.iter().take(5) {
                    let Ok(text) = read_playlist(&core, url) else {
                        eprintln!("[gtk4] livetv: cannot read playlist {name}");
                        continue;
                    };
                    let channels = nuvio_app::services::livetv::parse_m3u(&text, 5000);
                    playlist_channels += channels.len();
                    for channel in channels {
                        list.channels.push(channel);
                    }
                    eprintln!("[gtk4] livetv: playlist {name} -> {} channels", playlist_channels);
                }
                eprintln!(
                    "[gtk4] livetv: total {} channels ({} from playlists)",
                    list.channels.len(),
                    playlist_channels
                );
                if list.channels.is_empty() {
                    list.channels = nuvio_app::services::livetv::fallback_channels();
                }
                list.categories = nuvio_app::services::livetv::categories(&list.channels);
                nuvio_app::services::livetv::remember_m3u(&list.channels);
                list
            },
            move |list| {
                *screen.channels.borrow_mut() = list.channels;
                *screen.categories_data.borrow_mut() = list.categories.clone();
                screen.status.set_text(&crate::gtk_ui::i18n::t_fmt("{} قناة", &[format!("{}", screen.channels.borrow().len())]));
                if let Some((name, _)) = list.categories.first() {
                    *screen.category.borrow_mut() = Some(name.clone());
                }
                screen.build_categories(&list.categories);
                screen.render_list();
                // The portal's big channel list arrives after the UI is already usable.
                screen.infer_and_save_portals();
                screen.load_xtream_live();
            },
        );
    }

    /// Extracts Xtream credentials from M3U stream URLs so Movies/Series work automatically.
    fn infer_and_save_portals(self: &Rc<Self>) {
        let mut portals = self.portals.borrow().clone();
        for channel in self.channels.borrow().iter() {
            let Some(url) = channel.url.as_deref() else { continue };
            let Some(portal) = xtream::infer_from_url(url) else { continue };
            if !portals
                .iter()
                .any(|known| known.server == portal.server && known.username == portal.username)
            {
                portals.push(portal);
            }
        }
        xtream::save_portals(&self.core, &portals);
        *self.portals.borrow_mut() = portals;
    }

    /// Loads the portal's full live list in the background and merges it into the fast M3U list.
    fn load_xtream_live(self: &Rc<Self>) {
        let portals = self.portals.borrow().clone();
        if portals.is_empty() {
            return;
        }
        let core = self.core.clone();
        let screen = self.clone();
        run_blocking(
            "nuvio-xtream-live",
            move || {
                let mut out = Vec::new();
                let mut expiry = None;
                for (index, portal) in portals.into_iter().enumerate() {
                    if index == 0 {
                        expiry = core.runtime.block_on(xtream::fetch_expiry(&core.client, &portal));
                    }
                    if let Ok((_, channels)) = core
                        .runtime
                        .block_on(xtream::fetch_live(&core.client, &portal))
                    {
                        out.extend(channels);
                    }
                }
                Ok::<(Vec<Channel>, Option<String>), String>((out, expiry))
            },
            move |result| {
                let Ok((channels, expiry)) = result else { return };
                {
                    let mut all = screen.channels.borrow_mut();
                    let mut by_name: std::collections::HashMap<String, usize> = all
                        .iter()
                        .enumerate()
                        .map(|(index, channel)| (channel.name.clone(), index))
                        .collect();
                    for channel in channels {
                        if let Some(&index) = by_name.get(&channel.name) {
                            let current = &mut all[index];
                            if current.logo.is_none() {
                                current.logo = channel.logo;
                            }
                            if current.genres.is_empty() {
                                current.genres = channel.genres;
                            }
                        } else {
                            by_name.insert(channel.name.clone(), all.len());
                            all.push(channel);
                        }
                    }
                }
                let total = screen.channels.borrow().len();
                if let Some(portal) = screen.portals.borrow().first().cloned() {
                    screen.heading.set_text(&portal.name);
                    screen.portal_meta.set_text(&match expiry {
                        Some(date) => crate::gtk_ui::i18n::t_fmt("ينتهي في {}  ·  {} قناة", &[format!("{}", date), format!("{}", total)]),
                        None => crate::gtk_ui::i18n::t_fmt("{} قناة", &[format!("{}", total)]),
                    });
                }
                let categories = nuvio_app::services::livetv::categories(&screen.channels.borrow());
                *screen.categories_data.borrow_mut() = categories.clone();
                screen.build_categories(&categories);
                if screen.category.borrow().is_none() {
                    *screen.category.borrow_mut() = categories.first().map(|(name, _)| name.clone());
                    screen.update_chip_states();
                }
                screen.render_list();
            },
        );
    }

    fn build_categories(self: &Rc<Self>, categories: &[(String, usize)]) {
        while let Some(child) = self.categories.first_child() {
            self.categories.remove(&child);
        }
        self.chip_buttons.borrow_mut().clear();
        let total = self.channels.borrow().len();
        let favorite_count = self.favorites.borrow().len();
        self.cat_count
            .set_text(&crate::gtk_ui::i18n::t_fmt("{} تصنيفاً", &[format!("{}", categories.len())]));
        let mut entries: Vec<(Option<String>, String, usize)> = vec![
            (None, t("الكل"), total),
            (
                Some("__favorites__".into()),
                t("★ المفضلة"),
                favorite_count,
            ),
            (Some("__matches__".into()), t("⚽ مباريات اليوم"), 0),
        ];
        let query = self.category_search.text().trim().to_lowercase();
        let mut sorted = categories.to_vec();
        if self.cat_az.get() {
            sorted.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
        }
        entries.extend(
            sorted
                .iter()
                .filter(|(name, _)| query.is_empty() || name.to_lowercase().contains(&query))
                .map(|(name, count)| (Some(name.clone()), name.clone(), *count)),
        );
        for (key, label, count) in entries {
            let button = Button::new();
            button.add_css_class("cat-item");
            let row = GtkBox::new(Orientation::Horizontal, 10);
            row.set_direction(crate::gtk_ui::i18n::text_direction());
            let name = Label::new(Some(&label));
            name.add_css_class("cat-name");
            name.set_hexpand(true);
            name.set_xalign(crate::gtk_ui::i18n::start_align());
            name.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            let count_label = Label::new(Some(&count.to_string()));
            count_label.add_css_class("count");
            row.append(&name);
            row.append(&count_label);
            button.set_child(Some(&row));
            self.chip_buttons
                .borrow_mut()
                .push((key.clone(), button.clone()));
            {
                let screen = self.clone();
                button.connect_clicked(move |_| {
                    *screen.category.borrow_mut() = key.clone();
                    screen.update_chip_states();
                    screen.render_list();
                });
            }
            self.categories.append(&button);
        }
        self.update_chip_states();
    }

    fn select_channel(self: &Rc<Self>, channel: &Channel) {
        if self.suppress_selection.get() {
            return;
        }
        *self.current.borrow_mut() = Some(channel.key.clone());
        *self.current_channel.borrow_mut() = Some(channel.clone());
        // Do not refill the store from inside a selection notification: that selects the first
        // row again and recurses forever. ListView already paints the selected row.
        self.update_preview(channel);
        if let Some(url) = channel.url.as_deref() {
            self.preview_player.play(url.to_string(), &channel.name);
        }
        self.load_epg(channel.key.clone(), channel.name.clone());
    }

    fn update_preview(self: &Rc<Self>, channel: &Channel) {
        clear_box(&self.preview_info);
        let row = GtkBox::new(Orientation::Horizontal, 12);
        row.set_direction(crate::gtk_ui::i18n::text_direction());
        let logo = gtk4::Picture::new();
        logo.set_content_fit(ContentFit::Contain);
        logo.set_size_request(crate::gtk_ui::px(72), crate::gtk_ui::px(72));
        logo.add_css_class("channel-logo");
        if let Some(url) = channel.logo.as_deref().filter(|url| !url.trim().is_empty()) {
            image_loader::load_image_async(&logo, Some(url));
        }
        row.append(&logo);
        let text = GtkBox::new(Orientation::Vertical, 4);
        text.set_direction(crate::gtk_ui::i18n::text_direction());
        text.set_hexpand(true);
        text.set_valign(Align::Center);
        let name = Label::new(Some(&channel.name));
        name.add_css_class("preview-title");
        name.set_xalign(crate::gtk_ui::i18n::start_align());
        name.set_halign(Align::Fill);
        name.set_wrap(true);
        let meta = Label::new(Some(&format!(
            "{} · {}",
            channel.addon_name,
            channel.genres.first().cloned().unwrap_or_default()
        )));
        meta.add_css_class("muted");
        meta.set_xalign(crate::gtk_ui::i18n::start_align());
        meta.set_halign(Align::Fill);
        meta.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        text.append(&name);
        text.append(&meta);
        row.append(&text);
        self.preview_info.append(&row);
        // Playback lives in the small player and its own fullscreen window; no extra button.
    }

    /// Program guide of the selected channel (web `EpgGuide`), fetched from its addon's meta.
    fn load_epg(self: &Rc<Self>, key: String, name: String) {
        let generation = self.epg_generation.get() + 1;
        self.epg_generation.set(generation);
        clear_box(&self.epg_box);
        let heading = Label::new(Some(&crate::gtk_ui::i18n::t_fmt("دليل البرامج — {}", &[format!("{}", name)])));
        heading.add_css_class("row-title");
        heading.set_xalign(crate::gtk_ui::i18n::start_align());
        heading.set_halign(Align::Fill);
        heading.set_wrap(true);
        self.epg_box.append(&heading);
        let loading = Label::new(Some(&t("جارٍ تحميل البرامج…")));
        loading.add_css_class("muted");
        loading.set_xalign(crate::gtk_ui::i18n::start_align());
        loading.set_halign(Align::Fill);
        self.epg_box.append(&loading);

        let core = self.core.clone();
        let screen = self.clone();
        let guide_key = key.clone();
        run_blocking(
            "nuvio-epg",
            move || {
                let now = nuvio_store::library::now_ms();
                if let Some(view) = core.epg.cached(&key, now) {
                    return Ok::<nuvio_app::services::epg::EpgView, String>(view);
                }
                let Some((instance, content_type, meta_id)) = nuvio_app::services::livetv::split_key(&key) else {
                    return Ok(core.epg.update(&key, Vec::new(), now));
                };
                let loaded = core.runtime.block_on(core.addons.loaded()).map_err(|error| error.to_string())?;
                let Some(owner) = loaded
                    .manifests
                    .iter()
                    .find(|manifest| nuvio_app::services::addons::addon_instance_id(manifest) == instance)
                else {
                    return Ok(core.epg.update(&key, Vec::new(), now));
                };
                if !owner.supports_resource("meta", content_type, meta_id) {
                    return Ok(core.epg.update(&key, Vec::new(), now));
                }
                let url = nuvio_core::url::build_resource_url(
                    &owner.transport_url,
                    "meta",
                    content_type,
                    meta_id,
                    None,
                );
                let text = core
                    .runtime
                    .block_on(core.client.get_text(&url, true))
                    .map_err(|error| error.to_string())?;
                let description = nuvio_core::meta::parse_meta(&text)
                    .ok()
                    .and_then(|meta| meta.description)
                    .unwrap_or_default();
                let offset = local_offset_minutes();
                Ok(core.epg.update(
                    &key,
                    nuvio_app::services::epg::parse_schedule(&description, now, offset),
                    now,
                ))
            },
            move |result| {
                if screen.epg_generation.get() != generation {
                    return;
                }
                clear_box(&screen.epg_box);
                let heading = Label::new(Some(&crate::gtk_ui::i18n::t_fmt("دليل البرامج — {}", &[format!("{}", name)])));
                heading.add_css_class("row-title");
                heading.set_xalign(crate::gtk_ui::i18n::start_align());
                heading.set_halign(Align::Fill);
                heading.set_wrap(true);
                screen.epg_box.append(&heading);
                match result {
                    Ok(view) if !view.programs.is_empty() => {
                        let now = nuvio_store::library::now_ms();
                        if let Some(program) = view
                            .programs
                            .iter()
                            .find(|program| program.start_ms <= now && now < program.end_ms)
                        {
                            screen
                                .guide_titles
                                .borrow_mut()
                                .insert(guide_key.clone(), program.title.clone());
                        }
                        screen.render_epg(view);
                        // Rebuilding a 29k-row store on every guide answer would freeze the UI.
                        if screen.channels.borrow().len() <= 2000 {
                            screen.render_list();
                        }
                    }
                    Ok(_) => {
                        screen.guide_titles.borrow_mut().remove(&guide_key);
                        if screen.channels.borrow().len() <= 2000 {
                            screen.render_list();
                        }
                        let empty = Label::new(Some(&t("هذه القناة لا تنشر دليل البرامج.")));
                        empty.add_css_class("muted");
                        empty.set_wrap(true);
                        empty.set_xalign(crate::gtk_ui::i18n::start_align());
                        empty.set_halign(Align::Fill);
                        screen.epg_box.append(&empty);
                    }
                    Err(error) => {
                        let error = Label::new(Some(&crate::gtk_ui::i18n::t_fmt("تعذّر تحميل البرامج: {}", &[format!("{}", error)])));
                        error.add_css_class("muted");
                        error.set_wrap(true);
                        error.set_xalign(crate::gtk_ui::i18n::start_align());
                        error.set_halign(Align::Fill);
                        screen.epg_box.append(&error);
                    }
                }
            },
        );
    }

    fn render_epg(self: &Rc<Self>, view: nuvio_app::services::epg::EpgView) {
        let now = nuvio_store::library::now_ms();
        let offset = local_offset_minutes();
        for program in view.programs {
            let is_now = program.start_ms <= now && now < program.end_ms;
            let past = program.end_ms <= now;
            let row = GtkBox::new(Orientation::Horizontal, 10);
            row.set_direction(crate::gtk_ui::i18n::text_direction());
            row.add_css_class("epg-item");
            if is_now {
                row.add_css_class("now");
            }
            if past {
                row.add_css_class("past");
            }

            let time = GtkBox::new(Orientation::Vertical, 0);
            time.add_css_class("epg-time");
            let start = Label::new(Some(&hhmm(program.start_ms, offset)));
            start.add_css_class("epg-time-start");
            let end = Label::new(Some(&hhmm(program.end_ms, offset)));
            end.add_css_class("muted");
            time.append(&start);
            time.append(&end);
            row.append(&time);

            let text = GtkBox::new(Orientation::Vertical, 4);
            text.set_hexpand(true);
            text.set_direction(crate::gtk_ui::i18n::text_direction());
            let title_row = GtkBox::new(Orientation::Horizontal, 6);
            title_row.set_direction(crate::gtk_ui::i18n::text_direction());
            if is_now {
                let badge = Label::new(Some(&t("الآن")));
                badge.add_css_class("epg-badge");
                title_row.append(&badge);
            }
            let title = Label::new(Some(&program.title));
            title.add_css_class("epg-title");
            title.set_xalign(crate::gtk_ui::i18n::start_align());
            title.set_halign(Align::Fill);
            title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            title_row.append(&title);
            text.append(&title_row);
            if is_now {
                if let Some(description) = program.description.filter(|text| !text.is_empty()) {
                    let description = Label::new(Some(&description));
                    description.add_css_class("epg-desc");
                    description.set_xalign(crate::gtk_ui::i18n::start_align());
                    description.set_halign(Align::Fill);
                    description.set_wrap(true);
                    description.set_lines(3);
                    description.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                    text.append(&description);
                }
                let fraction = if program.end_ms > program.start_ms {
                    ((now - program.start_ms) as f64 / (program.end_ms - program.start_ms) as f64)
                        .clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let progress = gtk4::ProgressBar::new();
                progress.set_fraction(fraction);
                progress.add_css_class("epg-progress");
                text.append(&progress);
            }
            row.append(&text);
            self.epg_box.append(&row);
        }
    }

    fn update_chip_states(&self) {
        let current = self.category.borrow().clone();
        for (category, button) in self.chip_buttons.borrow().iter() {
            if *category == current {
                button.add_css_class("active");
            } else {
                button.remove_css_class("active");
            }
        }
    }

    fn portal_dialog(self: &Rc<Self>) {
        let Some(parent) = self.root.root().and_then(|root| root.downcast::<Window>().ok()) else {
            return;
        };
        let window = Window::builder()
            .title(&t("إضافة مصدر"))
            .transient_for(&parent)
            .modal(true)
            .default_width(560)
            .build();
        let root = GtkBox::new(Orientation::Vertical, 12);
        root.set_direction(crate::gtk_ui::i18n::text_direction());
        root.set_margin_top(18);
        root.set_margin_bottom(18);
        root.set_margin_start(18);
        root.set_margin_end(18);

        let tabs = GtkBox::new(Orientation::Horizontal, 6);
        tabs.set_direction(crate::gtk_ui::i18n::text_direction());
        let tab_xtream = Button::with_label(&t("سيرفر Xtream"));
        tab_xtream.add_css_class("chip");
        tab_xtream.add_css_class("active");
        let tab_m3u = Button::with_label(&t("ملف أو رابط M3U"));
        tab_m3u.add_css_class("chip");
        tabs.append(&tab_xtream);
        tabs.append(&tab_m3u);
        root.append(&tabs);

        let stack = gtk4::Stack::new();
        stack.set_transition_type(gtk4::StackTransitionType::Crossfade);
        stack.set_transition_duration(120);

        // ---- Xtream portal ----
        let xtream_page = GtkBox::new(Orientation::Vertical, 8);
        xtream_page.set_direction(crate::gtk_ui::i18n::text_direction());
        let x_title = Label::new(Some(&t("أضف بوابة Xtream Codes")));
        x_title.add_css_class("row-title");
        x_title.set_xalign(crate::gtk_ui::i18n::start_align());
        x_title.set_halign(Align::Fill);
        let x_note = Label::new(Some(&t("بيانات الدخول من مزوّد الخدمة. تُحفظ على هذا الجهاز فقط.")));
        x_note.add_css_class("muted");
        x_note.set_wrap(true);
        x_note.set_xalign(crate::gtk_ui::i18n::start_align());
        x_note.set_halign(Align::Fill);
        let server = Entry::new();
        server.set_placeholder_text(Some("http://example.com:8080"));
        let user = Entry::new();
        user.set_placeholder_text(Some("username"));
        let pass = Entry::new();
        pass.set_placeholder_text(Some("password"));
        pass.set_visibility(false);
        let name = Entry::new();
        name.set_placeholder_text(Some(&t("اسم المصدر (اختياري)")));
        let add = Button::with_label(&t("إضافة"));
        add.add_css_class("primary");
        add.set_halign(Align::Start);
        let x_status = Label::new(None);
        x_status.add_css_class("muted");
        x_status.set_wrap(true);
        x_status.set_xalign(crate::gtk_ui::i18n::start_align());
        x_status.set_halign(Align::Fill);
        for (label, entry) in [
            (t("رابط السيرفر"), &server),
            (t("اسم المستخدم"), &user),
            (t("كلمة المرور"), &pass),
            (t("اسم المصدر"), &name),
        ] {
            let caption = Label::new(Some(&label));
            caption.add_css_class("muted");
            caption.set_xalign(crate::gtk_ui::i18n::start_align());
            caption.set_halign(Align::Fill);
            xtream_page.append(&caption);
            xtream_page.append(entry);
        }
        xtream_page.append(&add);
        xtream_page.append(&x_status);
        stack.add_named(&xtream_page, Some("xtream"));

        // ---- M3U file / address ----
        let m3u_page = GtkBox::new(Orientation::Vertical, 8);
        m3u_page.set_direction(crate::gtk_ui::i18n::text_direction());
        let m_title = Label::new(Some(&t("أضف قائمة M3U")));
        m_title.add_css_class("row-title");
        m_title.set_xalign(crate::gtk_ui::i18n::start_align());
        m_title.set_halign(Align::Fill);
        let m_note = Label::new(Some(&t("عنوان يبدأ بـ http أو ملف .m3u على هذا الجهاز.")));
        m_note.add_css_class("muted");
        m_note.set_wrap(true);
        m_note.set_xalign(crate::gtk_ui::i18n::start_align());
        m_note.set_halign(Align::Fill);
        let m_name = Entry::new();
        m_name.set_placeholder_text(Some(&t("اسم القائمة (اختياري)")));
        let source = Entry::new();
        source.set_placeholder_text(Some(&t("https://…/playlist.m3u أو /home/…/list.m3u")));
        let file = Button::with_label(&t("اختيار ملف"));
        file.add_css_class("secondary");
        let import = Button::with_label(&t("استيراد"));
        import.add_css_class("primary");
        let m_status = Label::new(None);
        m_status.add_css_class("muted");
        m_status.set_wrap(true);
        m_status.set_xalign(crate::gtk_ui::i18n::start_align());
        m_status.set_halign(Align::Fill);
        m3u_page.append(&m_title);
        m3u_page.append(&m_note);
        m3u_page.append(&m_name);
        m3u_page.append(&source);
        m3u_page.append(&file);
        m3u_page.append(&import);
        m3u_page.append(&m_status);
        stack.add_named(&m3u_page, Some("m3u"));
        root.append(&stack);
        window.set_child(Some(&root));

        {
            let stack = stack.clone();
            let m3u_tab = tab_m3u.clone();
            let xtream_tab = tab_xtream.clone();
            tab_xtream.connect_clicked(move |_| {
                stack.set_visible_child_name("xtream");
                m3u_tab.remove_css_class("active");
                xtream_tab.add_css_class("active");
            });
        }
        {
            let stack = stack.clone();
            let m3u_tab = tab_m3u.clone();
            let xtream_tab = tab_xtream.clone();
            tab_m3u.connect_clicked(move |_| {
                stack.set_visible_child_name("m3u");
                xtream_tab.remove_css_class("active");
                m3u_tab.add_css_class("active");
            });
        }
        {
            let screen = self.clone();
            let window = window.clone();
            let status = x_status.clone();
            add.connect_clicked(move |_| {
                let server_text = server.text().trim().to_string();
                let username = user.text().trim().to_string();
                let password = pass.text().to_string();
                if server_text.is_empty() || username.is_empty() || password.is_empty() {
                    status.set_text(&t("أدخل رابط السيرفر واسم المستخدم وكلمة المرور."));
                    return;
                }
                let portal = Portal {
                    name: {
                        let value = name.text().trim().to_string();
                        if value.is_empty() { server_text.clone() } else { value }
                    },
                    server: server_text,
                    username,
                    password,
                };
                status.set_text(&t("جارٍ التحقق من البوابة…"));
                let core = screen.core.clone();
                let screen_done = screen.clone();
                let window_done = window.clone();
                let status_done = status.clone();
                run_blocking(
                    "nuvio-portal-add",
                    move || {
                        let (_, channels) = core
                            .runtime
                            .block_on(xtream::fetch_live(&core.client, &portal))?;
                        let mut portals = xtream::load_portals(&core);
                        portals.retain(|existing| {
                            !(existing.server == portal.server
                                && existing.username == portal.username)
                        });
                        portals.push(portal.clone());
                        xtream::save_portals(&core, &portals);
                        Ok::<_, String>(channels)
                    },
                    move |result| match result {
                        Ok(channels) => {
                            window_done.close();
                            *screen_done.portals.borrow_mut() =
                                xtream::load_portals(&screen_done.core);
                            screen_done.add_channels(channels);
                            screen_done.set_section(Section::Live);
                        }
                        Err(error) => status_done.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر الاتصال: {}", &[format!("{}", error)])),
                    },
                );
            });
        }
        {
            let source = source.clone();
            let window = window.clone();
            file.connect_clicked(move |_| {
                let source = source.clone();
                let window = window.clone();
                let dialog = gtk4::FileDialog::new();
                dialog.open(Some(&window), gtk4::gio::Cancellable::NONE, move |result| {
                    if let Ok(file) = result {
                        if let Some(path) = file.path() {
                            source.set_text(&path.to_string_lossy());
                        }
                    }
                });
            });
        }
        {
            let screen = self.clone();
            let window = window.clone();
            let status = m_status.clone();
            import.connect_clicked(move |_| {
                let link = source.text().trim().to_string();
                if link.is_empty() {
                    status.set_text(&t("أدخل رابط القائمة أو اختر ملفاً."));
                    return;
                }
                status.set_text(&t("جارٍ التحميل…"));
                let core = screen.core.clone();
                let playlist_name = m_name.text().trim().to_string();
                let saved_name = if playlist_name.is_empty() {
                    link.clone()
                } else {
                    playlist_name
                };
                let status_done = status.clone();
                let screen_done = screen.clone();
                let window_done = window.clone();
                run_blocking(
                    "nuvio-m3u",
                    move || {
                        let text = if link.starts_with('/') || link.starts_with("file://") {
                            let path = link.strip_prefix("file://").unwrap_or(&link);
                            std::fs::read_to_string(path).map_err(|error| error.to_string())?
                        } else {
                            core.runtime
                                .block_on(core.client.get_text(&link, true))
                                .map_err(|error| error.to_string())?
                                .to_string()
                        };
                        let channels = nuvio_app::services::livetv::parse_m3u(&text, 5000);
                        if channels.is_empty() {
                            return Err(t("لم يتم العثور على قنوات في القائمة."));
                        }
                        let mut saved: Vec<(String, String)> = core
                            .app_store
                            .read("gtk-m3u-playlists")
                            .ok()
                            .flatten()
                            .unwrap_or_default();
                        saved.retain(|(_, saved_url)| saved_url != &link);
                        saved.push((saved_name.clone(), link.clone()));
                        let _ = core.app_store.write("gtk-m3u-playlists", &saved);
                        Ok(channels)
                    },
                    move |result| match result {
                        Ok(channels) => {
                            window_done.close();
                            screen_done.add_channels(channels);
                        }
                        Err(error) => status_done.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر الاستيراد: {}", &[format!("{}", error)])),
                    },
                );
            });
        }
        window.present();
    }

    fn add_channels(self: &Rc<Self>, channels: Vec<Channel>) {
        nuvio_app::services::livetv::remember_m3u(&channels);
        let mut existing: std::collections::HashSet<String> =
            self.channels.borrow().iter().map(|channel| channel.name.clone()).collect();
        {
            let mut current = self.channels.borrow_mut();
            for channel in channels {
                if existing.insert(channel.name.clone()) {
                    current.push(channel);
                }
            }
        }
        self.status
            .set_text(&crate::gtk_ui::i18n::t_fmt("{} قناة", &[format!("{}", self.channels.borrow().len())]));
        self.render_list();
    }

    fn toggle_matches(self: &Rc<Self>) {
        eprintln!("[gtk4] matches toggle (was shown={})", *self.matches_shown.borrow());
        if *self.section.borrow() != Section::Live {
            self.set_section(Section::Live);
        }
        if *self.matches_shown.borrow() {
            *self.matches_shown.borrow_mut() = false;
            self.matches_scroll.set_visible(false);
            self.list_scroll.set_visible(true);
            self.matches_button.remove_css_class("active");
            return;
        }
        *self.matches_shown.borrow_mut() = true;
        self.matches_scroll.set_visible(true);
        self.list_scroll.set_visible(false);
        self.matches_button.add_css_class("active");
        if *self.matches_loaded.borrow() {
            return;
        }
        while let Some(child) = self.matches_box.first_child() {
            self.matches_box.remove(&child);
        }
        let loading = Label::new(Some(&t("جارٍ تحميل المباريات…")));
        loading.add_css_class("muted");
        loading.set_xalign(crate::gtk_ui::i18n::start_align());
        loading.set_halign(Align::Fill);
        self.matches_box.append(&loading);

        let core = self.core.clone();
        let channels = self.channels.borrow().clone();
        let screen = self.clone();
        run_blocking(
            "nuvio-matches",
            move || {
                let manifests = core
                    .runtime
                    .block_on(core.addons.loaded())
                    .map(|loaded| loaded.manifests.clone())
                    .unwrap_or_default();
                core.runtime.block_on(nuvio_app::services::matches::load(
                    &core.client,
                    &manifests,
                    &channels,
                    &core.epg,
                    0,
                ))
            },
            move |view| {
                eprintln!(
                    "[gtk4] matches loaded: {} (error={:?})",
                    view.matches.len(),
                    view.error
                );
                *screen.matches_loaded.borrow_mut() = true;
                while let Some(child) = screen.matches_box.first_child() {
                    screen.matches_box.remove(&child);
                }
                if let Some(error) = view.error {
                    let label = Label::new(Some(&crate::gtk_ui::i18n::t_fmt("تعذّر تحميل المباريات: {}", &[format!("{}", error)])));
                    label.add_css_class("muted");
                    label.set_xalign(crate::gtk_ui::i18n::start_align());
                    label.set_halign(Align::Fill);
                    screen.matches_box.append(&label);
                    return;
                }
                if view.matches.is_empty() {
                    let label = Label::new(Some(&t("لا مباريات اليوم.")));
                    label.add_css_class("muted");
                    label.set_xalign(crate::gtk_ui::i18n::start_align());
                    label.set_halign(Align::Fill);
                    screen.matches_box.append(&label);
                    return;
                }
                for game in view.matches {
                    let row = GtkBox::new(Orientation::Vertical, 4);
                    row.set_direction(crate::gtk_ui::i18n::text_direction());
                    row.add_css_class("episode-row");
                    let top = GtkBox::new(Orientation::Horizontal, 8);
                    top.set_direction(crate::gtk_ui::i18n::text_direction());
                    let name = Label::new(Some(&format!("{} — {}", game.league, game.name)));
                    name.add_css_class("episode-title");
                    name.set_xalign(crate::gtk_ui::i18n::start_align());
                    name.set_halign(Align::Fill);
                    name.set_hexpand(true);
                    name.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                    let clock = format_utc(game.start_ms);
                    let time = Label::new(Some(&match game.state {
                        "live" => crate::gtk_ui::i18n::t_fmt("مباشر · {}", &[format!("{}", clock)]),
                        "finished" => crate::gtk_ui::i18n::t_fmt("انتهت · {}", &[format!("{}", clock)]),
                        _ => clock,
                    }));
                    time.add_css_class(if game.state == "live" { "live-match" } else { "muted" });
                    top.append(&time);
                    top.append(&name);
                    row.append(&top);
                    let detail = if game.status.is_empty() {
                        String::new()
                    } else {
                        game.status.clone()
                    };
                    if !detail.is_empty() {
                        let status = Label::new(Some(&detail));
                        status.add_css_class("muted");
                        status.set_xalign(crate::gtk_ui::i18n::start_align());
                        status.set_halign(Align::Fill);
                        row.append(&status);
                    }
                    if !game.channels.is_empty() {
                        let channels = GtkBox::new(Orientation::Horizontal, 6);
                        channels.set_direction(crate::gtk_ui::i18n::text_direction());
                        for channel in game.channels.iter().take(5) {
                            let button = Button::with_label(&channel.name);
                            button.add_css_class("chip");
                            let key = channel.key.clone();
                            let screen = screen.clone();
                            button.connect_clicked(move |_| screen.play_key(&key));
                            channels.append(&button);
                        }
                        row.append(&channels);
                    }
                    screen.matches_box.append(&row);
                }
            },
        );
    }

    fn play_key(self: &Rc<Self>, key: &str) {
        let channels = self.channels.borrow().clone();
        if let Some(channel) = channels.iter().find(|channel| channel.key == key).cloned() {
            (self.on_play)(channel);
        }
    }

    fn render_list(self: &Rc<Self>) {
        self.suppress_selection.set(true);
        self.channel_store.remove_all();
        let query = self.search.text().trim().to_lowercase();
        let category = self.category.borrow().clone();
        let channels = self.channels.borrow().clone();
        let total_channels = channels.len();
        let favorites = self.favorites.borrow().clone();
        let title = match category.as_deref() {
            None => t("كل القنوات"),
            Some("__favorites__") => t("★ المفضلة"),
            Some(name) => name.to_string(),
        };
        self.list_title.set_text(&title);
        let mut matched_channels: Vec<Channel> = channels
            .into_iter()
            .filter(|channel| {
                if let Some(category) = category.as_deref() {
                    if category == "__favorites__" {
                        if !favorites.contains(&channel.key) {
                            return false;
                        }
                    } else if !channel.genres.iter().any(|genre| genre == category) {
                        return false;
                    }
                }
                query.is_empty()
                    || channel.name.to_lowercase().contains(&query)
                    || channel
                        .genres
                        .iter()
                        .any(|genre| genre.to_lowercase().contains(&query))
            })
            .collect();
        match *self.channel_sort.borrow() {
            ChannelSort::Portal => {}
            ChannelSort::Az => matched_channels.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
            ChannelSort::Za => matched_channels.sort_by(|a, b| b.name.to_lowercase().cmp(&a.name.to_lowercase())),
        }
        let total_matched = matched_channels.len();
        // "All" can mean 29k streams; keep the UI responsive with the first screenful of groups.
        matched_channels.truncate(5000);
        let matched = matched_channels.len();
        for channel in matched_channels {
            self.channel_store
                .append(&glib::BoxedAnyObject::new(channel));
        }
        eprintln!(
            "[gtk4] livetv list: total={} matched={} category={:?}",
            total_channels,
            matched,
            category
        );
        self.suppress_selection.set(false);
        if matched == 0 && total_channels > 0 {
            self.status.set_text(&t("لا قنوات تطابق البحث."));
        } else if total_matched > matched {
            self.status
                .set_text(&crate::gtk_ui::i18n::t_fmt("{} من {} قناة", &[format!("{}", matched), format!("{}", total_matched)]));
        } else {
            self.status.set_text(&crate::gtk_ui::i18n::t_fmt("{} قناة", &[format!("{}", matched)]));
        }
    }

    fn toggle_favorite_channel(self: &Rc<Self>, key: &str) {
        let profile = self.core.active_profile();
        let mut map = self.core.app_store.live_tv_favorites().unwrap_or_default();
        let mut keys = map.remove(&profile).unwrap_or_default();
        if let Some(position) = keys.iter().position(|item| item == key) {
            keys.remove(position);
        } else {
            keys.push(key.to_string());
        }
        let _ = self.core.app_store.set_live_tv_favorites(profile, keys.clone());
        *self.favorites.borrow_mut() = keys.into_iter().collect();
        let categories = self.categories_data.borrow().clone();
        self.build_categories(&categories);
        self.render_list();
    }

}

fn clear_box(container: &GtkBox) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

fn clear_flow(container: &FlowBox) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

#[cfg(unix)]
fn local_offset_minutes() -> i64 {
    // SAFETY: localtime_r writes into the provided tm and reads only the time value.
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut tm).is_null() {
            return 0;
        }
        (tm.tm_gmtoff / 60) as i64
    }
}

/// Windows has no `localtime_r`/`tm_gmtoff`; GLib gives the same offset in microseconds.
#[cfg(windows)]
fn local_offset_minutes() -> i64 {
    glib::DateTime::now_local()
        .map(|local| local.utc_offset().0 / 60_000_000)
        .unwrap_or(0)
}

fn hhmm(epoch_ms: i64, offset_minutes: i64) -> String {
    let minutes = (epoch_ms / 60_000 + offset_minutes).rem_euclid(24 * 60);
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

fn format_utc(epoch_ms: i64) -> String {
    let seconds = (epoch_ms / 1000).rem_euclid(86_400);
    format!("{:02}:{:02}", seconds / 3600, (seconds % 3600) / 60)
}

/// Reads a saved playlist from either an http(s) URL or a local file path.
fn read_playlist(core: &nuvio_app::AppCore, url: &str) -> Result<String, String> {
    if url.starts_with('/') || url.starts_with("file://") {
        let path = url.strip_prefix("file://").unwrap_or(url);
        std::fs::read_to_string(path).map_err(|error| error.to_string())
    } else {
        core.runtime
            .block_on(core.client.get_text(url, false))
            .map(|text| text.to_string())
            .map_err(|error| error.to_string())
    }
}
