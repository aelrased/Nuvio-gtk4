//! Native GTK4 full player: one `GLArea` for mpv, a CSS overlay for the chrome.

use crate::gl_loader;
use crate::gtk_ui::i18n::t;
use crate::gtk_ui::player_menus::{
    EnhanceCallbacks, EnhanceCommand, EnhanceMenu, PartyCallbacks, PartyPanel, PartyPanelView,
    SubtitleCallbacks, SubtitleChoice, SubtitleMenu,
};
use glow::HasContext;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, EventControllerKey, EventControllerMotion, EventControllerScroll,
    GestureClick, GLArea, Label, Orientation, Overlay, Popover, ProgressBar, Revealer,
    RevealerTransitionType, Scale, ScrolledWindow, Spinner,
};
use nuvio_player::render_gl::MpvGlContext;
use nuvio_core::skip::{Kind, Segment};
use nuvio_player::{Chapter, PlayerCommand, PlayerSnapshot, Track};
use nuvio_store::settings::SubtitleSettings;
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

struct PendingAttach {
    lib: PathBuf,
    handle: *mut c_void,
    on_ready: Box<dyn FnOnce()>,
}

#[derive(Clone)]
pub struct FullPlayerWidget {
    pub root: Overlay,
    gl_area: GLArea,
    title_label: Label,
    play_btn: Button,
    timeline: Scale,
    time_label: Label,
    volume_scale: Scale,
    mute_btn: Button,
    speed_btn: Button,
    audio_delay_label: Label,
    sub_delay_ms: Rc<Cell<i64>>,
    audio_delay_ms: Rc<Cell<i64>>,
    sync_progress: ProgressBar,
    syncing: Rc<Cell<bool>>,
    sub_menu: SubtitleMenu,
    party_btn: Button,
    party_panel: PartyPanel,
    enh_menu: EnhanceMenu,
    skip_btn: Button,
    skip_target: Rc<Cell<Option<f64>>>,
    skip_segments: Rc<RefCell<Vec<Segment>>>,
    spinner: Spinner,
    error_label: Label,
    audio_list: GtkBox,
    chapters_btn: Button,
    chapters_popover: Popover,
    chapters_list: GtkBox,
    last_chapters: Rc<RefCell<Vec<Chapter>>>,
    last_snapshot: Rc<RefCell<PlayerSnapshot>>,
    stats_label: Label,
    p2p_line: Rc<RefCell<Option<String>>>,
    next_btn: Button,
    next_action: Rc<RefCell<Option<Rc<dyn Fn()>>>>,
    next_autoplay: Rc<Cell<bool>>,
    next_fired: Rc<Cell<bool>>,
    auto_skip: Rc<RefCell<Vec<Kind>>>,
    last_auto_skip: Rc<Cell<f64>>,
    gl_ctx: Rc<RefCell<Option<MpvGlContext>>>,
    gl: Rc<RefCell<Option<glow::Context>>>,
    pending: Rc<RefCell<Option<PendingAttach>>>,
    snapshots: Rc<RefCell<Option<mpsc::Receiver<PlayerSnapshot>>>>,
    last_tracks: Rc<RefCell<Vec<Track>>>,
    seeking: Rc<Cell<bool>>,
    is_muted: Rc<Cell<bool>>,
    needs_render: Arc<AtomicBool>,
    diag_pixels: Rc<Cell<bool>>,
    on_command: Rc<dyn Fn(PlayerCommand)>,
    on_close: Rc<dyn Fn()>,
}

impl FullPlayerWidget {
    pub fn new(
        on_command: impl Fn(PlayerCommand) + 'static,
        on_close: impl Fn() + 'static,
        on_sync_ear: impl Fn() + 'static,
        on_sync_reference: impl Fn() + 'static,
        on_pip: impl Fn() + 'static,
        on_sources: impl Fn() + 'static,
        on_submit_intro: impl Fn(f64) + 'static,
        on_subtitle_search: impl Fn() + 'static,
        on_subtitle_load: impl Fn(usize) + 'static,
        on_subtitle_settings: impl Fn(SubtitleSettings) + 'static,
        on_sync_undo: impl Fn() + 'static,
        party_callbacks: PartyCallbacks,
    ) -> Self {
        let on_command = Rc::new(on_command);
        let on_close = Rc::new(on_close);
        let on_sync_ear = Rc::new(on_sync_ear);
        let on_sync_reference = Rc::new(on_sync_reference);
        let on_sync_undo = Rc::new(on_sync_undo);
        let on_pip = Rc::new(on_pip);
        let on_sources = Rc::new(on_sources);
        let on_submit_intro = Rc::new(on_submit_intro);
        let on_subtitle_search = Rc::new(on_subtitle_search);
        let on_subtitle_load = Rc::new(on_subtitle_load);
        let on_subtitle_settings = Rc::new(on_subtitle_settings);
        let gl_ctx: Rc<RefCell<Option<MpvGlContext>>> = Rc::new(RefCell::new(None));
        let gl: Rc<RefCell<Option<glow::Context>>> = Rc::new(RefCell::new(None));
        let pending: Rc<RefCell<Option<PendingAttach>>> = Rc::new(RefCell::new(None));
        let snapshots: Rc<RefCell<Option<mpsc::Receiver<PlayerSnapshot>>>> =
            Rc::new(RefCell::new(None));
        let last_tracks: Rc<RefCell<Vec<Track>>> = Rc::new(RefCell::new(Vec::new()));
        let seeking = Rc::new(Cell::new(false));
        let is_muted = Rc::new(Cell::new(false));
        let needs_render = Arc::new(AtomicBool::new(false));
        let diag_pixels = Rc::new(Cell::new(false));
        let syncing = Rc::new(Cell::new(false));
        let skip_target: Rc<Cell<Option<f64>>> = Rc::new(Cell::new(None));
        let skip_segments: Rc<RefCell<Vec<Segment>>> = Rc::new(RefCell::new(Vec::new()));
        let last_chapters: Rc<RefCell<Vec<Chapter>>> = Rc::new(RefCell::new(Vec::new()));
        let last_snapshot: Rc<RefCell<PlayerSnapshot>> = Rc::new(RefCell::new(PlayerSnapshot::default()));
        let p2p_line: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
        let next_action: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
        let next_autoplay = Rc::new(Cell::new(false));
        let next_fired = Rc::new(Cell::new(false));
        let auto_skip: Rc<RefCell<Vec<Kind>>> = Rc::new(RefCell::new(Vec::new()));
        let last_auto_skip = Rc::new(Cell::new(-1.0));

        let error_label = Label::new(None);
        error_label.add_css_class("error-panel");
        error_label.set_visible(false);
        error_label.set_wrap(true);
        error_label.set_max_width_chars(60);
        error_label.set_halign(Align::Center);
        error_label.set_valign(Align::Center);

        let gl_area = GLArea::new();
        gl_area.set_hexpand(true);
        gl_area.set_vexpand(true);
        gl_area.set_auto_render(false);
        gl_area.set_has_depth_buffer(false);
        gl_area.set_has_stencil_buffer(false);

        {
            let gl_ctx = gl_ctx.clone();
            let gl = gl.clone();
            let pending = pending.clone();
            let needs_render = needs_render.clone();
            let error_label = error_label.clone();
            gl_area.connect_realize(move |area| {
                let Some(pending) = pending.borrow_mut().take() else {
                    return;
                };
                attach_now(area, &gl, &gl_ctx, &needs_render, &error_label, pending);
            });
        }
        {
            let gl_ctx = gl_ctx.clone();
            let gl = gl.clone();
            gl_area.connect_unrealize(move |area| {
                let _ = area.make_current();
                *gl_ctx.borrow_mut() = None;
                *gl.borrow_mut() = None;
            });
        }
        {
            let gl_ctx = gl_ctx.clone();
            let gl = gl.clone();
            let diag_pixels = diag_pixels.clone();
            gl_area.connect_render(move |area, _context| {
                if let Some(gl) = gl.borrow().as_ref() {
                    unsafe {
                        gl.clear_color(0.0, 0.0, 0.0, 1.0);
                        gl.clear(glow::COLOR_BUFFER_BIT);
                    }
                    if let Some(context) = gl_ctx.borrow().as_ref() {
                        let scale = area.scale_factor();
                        let width = (area.width() * scale).max(1);
                        let height = (area.height() * scale).max(1);
                        let fbo = unsafe { gl.get_parameter_i32(glow::DRAW_FRAMEBUFFER_BINDING) };
                        if let Err(error) = context.render(fbo, width, height) {
                            eprintln!("[gtk4] render: {error}");
                        } else if diag_pixels.get() && fbo > 0 {
                            diag_pixels.set(false);
                            diagnostic_pixels(gl, fbo, width, height);
                        }
                    }
                }
                glib::Propagation::Stop
            });
        }
        {
            let needs_render = needs_render.clone();
            let gl_area = gl_area.clone();
            glib::timeout_add_local(Duration::from_millis(16), move || {
                if needs_render.swap(false, Ordering::AcqRel) && gl_area.is_realized() {
                    gl_area.queue_render();
                }
                glib::ControlFlow::Continue
            });
        }

        let skip_btn = Button::with_label(&t("تخطي"));
        skip_btn.add_css_class("skip-button");
        skip_btn.set_halign(Align::End);
        skip_btn.set_valign(Align::End);
        skip_btn.set_margin_end(22);
        skip_btn.set_margin_bottom(110);
        skip_btn.set_visible(false);
        {
            let commands = on_command.clone();
            let target = skip_target.clone();
            let button = skip_btn.clone();
            skip_btn.connect_clicked(move |_| {
                if let Some(end) = target.get() {
                    commands(PlayerCommand::Seek { seconds: end, relative: false });
                }
                button.set_visible(false);
            });
        }

        let next_btn = Button::with_label(&t("الحلقة التالية"));
        next_btn.add_css_class("skip-button");
        next_btn.set_halign(Align::End);
        next_btn.set_valign(Align::End);
        next_btn.set_margin_end(22);
        next_btn.set_margin_bottom(170);
        next_btn.set_visible(false);
        {
            let action = next_action.clone();
            next_btn.connect_clicked(move |_| {
                if let Some(action) = action.borrow().as_ref() {
                    action();
                }
            });
        }

        let root = Overlay::new();
        root.add_css_class("player-container");
        root.set_child(Some(&gl_area));
        root.add_overlay(&next_btn);
        root.add_overlay(&skip_btn);
        root.set_focusable(true);
        root.add_overlay(&error_label);

        let spinner = Spinner::new();
        spinner.set_size_request(crate::gtk_ui::px(48), crate::gtk_ui::px(48));
        spinner.set_visible(false);
        spinner.set_halign(Align::Center);
        spinner.set_valign(Align::Center);
        root.add_overlay(&spinner);

        // Top bar.
        let top_bar = GtkBox::new(Orientation::Horizontal, 14);
        top_bar.add_css_class("player-top-bar");
        top_bar.set_valign(Align::Start);

        let back_btn = Button::from_icon_name("go-previous-symbolic");
        back_btn.add_css_class("round-icon");
        {
            let on_close = on_close.clone();
            back_btn.connect_clicked(move |_| on_close());
        }

        let title_label = Label::new(Some("Nuvio Astra"));
        title_label.add_css_class("player-title");
        title_label.set_halign(Align::Start);
        title_label.set_hexpand(true);

        let intro_btn = Button::with_label(&t("إرسال توقيت"));
        intro_btn.add_css_class("pc-btn");
        intro_btn.set_tooltip_text(Some(&t("إرسال وقت المقدمة إلى IntroDB")));
        {
            let on_submit_intro = on_submit_intro.clone();
            let last_snapshot = last_snapshot.clone();
            intro_btn.connect_clicked(move |_| {
                let position = last_snapshot.borrow().time_pos;
                on_submit_intro(position);
            });
        }
        let party_btn = Button::with_label(&t("حفلة مشاهدة"));
        party_btn.add_css_class("pc-btn");
        party_btn.set_tooltip_text(Some(&t("حفلة مشاهدة")));
        let party_panel = PartyPanel::new(&party_btn, party_callbacks);
        {
            let panel = party_panel.clone();
            party_btn.connect_clicked(move |_| panel.popup());
        }
        top_bar.append(&back_btn);
        top_bar.append(&title_label);
        top_bar.append(&intro_btn);
        top_bar.append(&party_btn);

        let top_revealer = Revealer::new();
        top_revealer.set_transition_type(RevealerTransitionType::Crossfade);
        top_revealer.set_transition_duration(200);
        top_revealer.set_reveal_child(true);
        top_revealer.set_valign(Align::Start);
        top_revealer.set_child(Some(&top_bar));
        root.add_overlay(&top_revealer);

        // Bottom controls.
        let bottom_bar = GtkBox::new(Orientation::Vertical, 8);
        bottom_bar.add_css_class("player-controls-bar");
        bottom_bar.set_valign(Align::End);

        let timeline = Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 1.0);
        timeline.add_css_class("timeline-scale");
        timeline.set_draw_value(false);
        timeline.set_hexpand(true);

        {
            // GtkRange owns the drag gesture, so a GestureClick of ours never sees the release
            // (the seeking flag stayed stuck and no Seek was ever sent). `change-value` fires for
            // every user-driven move (drag, wheel, keys): hold the slider while it settles, then
            // seek once the user stops. A generation counter makes the older one-shot timers
            // no-ops instead of removing ids that already fired (glib panics on that).
            let seeking = seeking.clone();
            let command = on_command.clone();
            let generation = Rc::new(Cell::new(0u64));
            timeline.connect_change_value(move |_, _scroll, value| {
                seeking.set(true);
                let current = generation.get() + 1;
                generation.set(current);
                let seeking = seeking.clone();
                let command = command.clone();
                let generation = generation.clone();
                glib::timeout_add_local_once(Duration::from_millis(200), move || {
                    if generation.get() != current {
                        return;
                    }
                    seeking.set(false);
                    command(PlayerCommand::Seek {
                        seconds: value,
                        relative: false,
                    });
                });
                glib::Propagation::Proceed
            });
        }
        bottom_bar.append(&timeline);

        let controls_row = GtkBox::new(Orientation::Horizontal, 8);

        let play_btn = Button::from_icon_name("media-playback-pause-symbolic");
        play_btn.add_css_class("pc-btn");
        play_btn.add_css_class("pc-play");
        {
            let command = on_command.clone();
            play_btn.connect_clicked(move |_| command(PlayerCommand::TogglePause));
        }

        let rew_btn = Button::with_label("-10s");
        rew_btn.add_css_class("pc-btn");
        {
            let command = on_command.clone();
            rew_btn.connect_clicked(move |_| {
                command(PlayerCommand::Seek { seconds: -10.0, relative: true })
            });
        }

        let fwd_btn = Button::with_label("+10s");
        fwd_btn.add_css_class("pc-btn");
        fwd_btn.set_tooltip_text(Some(&t("+10 ثوانٍ (اضغط مطولاً للسرعة)")));
        {
            // Short press seeks +10 s; holding speeds up until release (web hold-to-speed).
            let hold = Rc::new(Cell::new(false));
            let timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
            let press = GestureClick::new();
            {
                let command = on_command.clone();
                let hold = hold.clone();
                let timer = timer.clone();
                press.connect_pressed(move |_, _, _, _| {
                    let command = command.clone();
                    let hold = hold.clone();
                    let timer_c = timer.clone();
                    let id = glib::timeout_add_local_once(Duration::from_millis(350), move || {
                        // The id must not stay in the slot after firing: removing it on release
                        // panics in glib ("Failed to remove source").
                        *timer_c.borrow_mut() = None;
                        hold.set(true);
                        command(PlayerCommand::SetSpeed { speed: 2.0 });
                    });
                    *timer.borrow_mut() = Some(id);
                });
            }
            {
                let command = on_command.clone();
                let hold = hold.clone();
                let timer = timer.clone();
                press.connect_released(move |_, _, _, _| {
                    if let Some(id) = timer.borrow_mut().take() {
                        id.remove();
                    }
                    if hold.replace(false) {
                        command(PlayerCommand::SetSpeed { speed: 1.0 });
                    } else {
                        command(PlayerCommand::Seek { seconds: 10.0, relative: true });
                    }
                });
            }
            fwd_btn.add_controller(press);
        }

        let time_label = Label::new(Some("00:00 / 00:00"));
        time_label.add_css_class("time-label");

        let spacer = GtkBox::new(Orientation::Horizontal, 0);
        spacer.set_hexpand(true);

        let right_panel = GtkBox::new(Orientation::Horizontal, 8);
        right_panel.add_css_class("pc-panel");

        let mute_btn = Button::from_icon_name("audio-volume-high-symbolic");
        mute_btn.add_css_class("pc-btn");
        {
            let command = on_command.clone();
            let muted = is_muted.clone();
            mute_btn.connect_clicked(move |_| {
                let next = !muted.get();
                muted.set(next);
                command(PlayerCommand::SetMute { mute: next });
            });
        }

        let volume_scale = Scale::with_range(Orientation::Horizontal, 0.0, 150.0, 5.0);
        volume_scale.add_css_class("volume-scale");
        volume_scale.set_width_request(crate::gtk_ui::px(85));
        volume_scale.set_draw_value(false);
        volume_scale.set_value(100.0);
        {
            let command = on_command.clone();
            volume_scale.connect_value_changed(move |scale| {
                command(PlayerCommand::SetVolume { volume: scale.value() })
            });
        }

        // Speed.
        let speed_btn = Button::with_label("1.0×");
        speed_btn.add_css_class("pc-btn");
        let speed_popover = Popover::new();
        speed_popover.add_css_class("player-popover");
        speed_popover.set_parent(&speed_btn);
        let speed_box = GtkBox::new(Orientation::Vertical, 4);
        for value in [0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0] {
            let button = Button::with_label(&format!("{value}×"));
            button.add_css_class("pc-btn");
            let command = on_command.clone();
            let popover = speed_popover.clone();
            button.connect_clicked(move |_| {
                command(PlayerCommand::SetSpeed { speed: value });
                popover.popdown();
            });
            speed_box.append(&button);
        }
        speed_popover.set_child(Some(&speed_box));
        {
            let popover = speed_popover.clone();
            speed_btn.connect_clicked(move |_| popover.popup());
        }

        // Audio tracks.
        let audio_btn = Button::from_icon_name("audio-speakers-symbolic");
        audio_btn.add_css_class("pc-btn");
        let audio_popover = Popover::new();
        audio_popover.add_css_class("player-popover");
        audio_popover.add_css_class("player-menu-popover");
        audio_popover.set_position(gtk4::PositionType::Top);
        audio_popover.set_parent(&audio_btn);
        let audio_list = GtkBox::new(Orientation::Vertical, 4);
        let audio_scroll = ScrolledWindow::builder()
            .min_content_width(340)
            .min_content_height(280)
            .max_content_height(520)
            .child(&audio_list)
            .build();
        let audio_delay_ms = Rc::new(Cell::new(0i64));
        let audio_delay_label = Label::new(Some(&t("تأخير الصوت: 0 ms")));
        let audio_delay_row = delay_row(
            &audio_delay_label,
            {
                let command = on_command.clone();
                let delay = audio_delay_ms.clone();
                let label = audio_delay_label.clone();
                move |step| {
                    let next = (delay.get() + step).clamp(-60_000, 60_000);
                    delay.set(next);
                    label.set_text(&crate::gtk_ui::i18n::t_fmt("تأخير الصوت: {} ms", &[format!("{}", next)]));
                    command(PlayerCommand::SetAudioDelay { ms: next });
                }
            },
        );
        let audio_content = GtkBox::new(Orientation::Vertical, 6);
        audio_content.append(&audio_delay_row);
        audio_content.append(&audio_scroll);
        audio_popover.set_child(Some(&audio_content));
        {
            let popover = audio_popover.clone();
            audio_btn.connect_clicked(move |_| popover.popup());
        }

        // Subtitles: file tracks, addon subtitles and the settings tab in one menu.
        let sync_progress = ProgressBar::new();
        sync_progress.set_show_text(false);
        sync_progress.set_visible(false);
        let sub_delay_ms = Rc::new(Cell::new(0i64));
        let command_for_delay = on_command.clone();
        let command_for_track = on_command.clone();
        let sub_menu = SubtitleMenu::new(SubtitleCallbacks {
            delay: Rc::new(move |ms| command_for_delay(PlayerCommand::SetSubtitleDelay { ms })),
            reset: Rc::new({
                let command = on_command.clone();
                move || {
                    command(PlayerCommand::SetSubtitleDelay { ms: 0 });
                    command(PlayerCommand::SetSubtitleSpeed { speed: 1.0 });
                }
            }),
            sync_ear: on_sync_ear.clone(),
            sync_reference: on_sync_reference.clone(),
            undo: on_sync_undo.clone(),
            search: on_subtitle_search.clone(),
            load: on_subtitle_load.clone(),
            track: Rc::new(move |id| command_for_track(PlayerCommand::SetSubtitleTrack { id })),
            style: on_subtitle_settings.clone(),
        });
        let sub_btn = Button::from_icon_name("media-view-subtitles-symbolic");
        sub_btn.add_css_class("pc-btn");
        sub_menu.popover().set_parent(&sub_btn);
        {
            let menu = sub_menu.clone();
            sub_btn.connect_clicked(move |_| menu.popup());
        }

        // Chapters.
        let chapters_btn = Button::from_icon_name("view-list-symbolic");
        chapters_btn.add_css_class("pc-btn");
        chapters_btn.set_tooltip_text(Some(&t("الفصول")));
        chapters_btn.set_visible(false);
        let chapters_popover = Popover::new();
        chapters_popover.add_css_class("player-popover");
        chapters_popover.set_parent(&chapters_btn);
        let chapters_list = GtkBox::new(Orientation::Vertical, 4);
        let chapters_scroll = ScrolledWindow::builder()
            .min_content_width(260)
            .max_content_height(320)
            .child(&chapters_list)
            .build();
        chapters_popover.set_child(Some(&chapters_scroll));
        {
            let popover = chapters_popover.clone();
            chapters_btn.connect_clicked(move |_| popover.popup());
        }

        // Picture mode (fit/fill/zoom/stretch).
        let resize_btn = Button::from_icon_name("video-display-symbolic");
        resize_btn.add_css_class("pc-btn");
        resize_btn.set_tooltip_text(Some(&t("وضع الصورة")));
        let resize_popover = Popover::new();
        resize_popover.add_css_class("player-popover");
        resize_popover.set_parent(&resize_btn);
        let resize_box = GtkBox::new(Orientation::Vertical, 4);
        for (label, mode) in [
            (t("ملاءمة"), nuvio_player::ResizeMode::Fit),
            (t("ملء"), nuvio_player::ResizeMode::Fill),
            (t("تكبير"), nuvio_player::ResizeMode::Zoom),
            (t("تمديد"), nuvio_player::ResizeMode::Stretch),
        ] {
            let button = Button::with_label(&label);
            button.add_css_class("pc-btn");
            let command = on_command.clone();
            let popover = resize_popover.clone();
            button.connect_clicked(move |_| {
                command(PlayerCommand::SetResizeMode { mode });
                popover.popdown();
            });
            resize_box.append(&button);
        }
        resize_popover.set_child(Some(&resize_box));
        {
            let popover = resize_popover.clone();
            resize_btn.connect_clicked(move |_| popover.popup());
        }

        // Statistics are still collected (P2P line) but the button is gone from the chrome.
        let stats_label = Label::new(None);

        // Sources of this playback (re-opens the sources window).
        let sources_btn = Button::from_icon_name("folder-videos-symbolic");
        sources_btn.add_css_class("pc-btn");
        sources_btn.set_tooltip_text(Some(&t("المصادر")));
        {
            let on_sources = on_sources.clone();
            sources_btn.connect_clicked(move |_| on_sources());
        }

        // Image enhancement: quality / effects / colour / smoothness.
        let command_for_enhance = on_command.clone();
        let enh_menu = EnhanceMenu::new(EnhanceCallbacks {
            command: Rc::new(move |command| match command {
                EnhanceCommand::Enhancement(enhancement) => {
                    command_for_enhance(PlayerCommand::SetEnhancement { enhancement })
                }
                EnhanceCommand::Motion(motion) => command_for_enhance(PlayerCommand::SetMotion { motion }),
                EnhanceCommand::Picture(picture) => command_for_enhance(PlayerCommand::SetPicture { picture }),
                EnhanceCommand::Compare(active) => command_for_enhance(PlayerCommand::SetCompare { active }),
            }),
        });
        let enh_btn = enh_menu.button().clone();
        {
            let popover = enh_menu.popover().clone();
            enh_btn.connect_clicked(move |_| popover.popup());
        }

        let pip_btn = Button::from_icon_name("view-restore-symbolic");
        pip_btn.add_css_class("pc-btn");
        pip_btn.set_tooltip_text(Some(&t("نافذة صغيرة (PiP)")));
        {
            let on_pip = on_pip.clone();
            pip_btn.connect_clicked(move |_| on_pip());
        }

        let fs_btn = Button::from_icon_name("view-fullscreen-symbolic");
        fs_btn.add_css_class("pc-btn");
        {
            let root_fs = root.clone();
            fs_btn.connect_clicked(move |_| {
                if let Some(window) = root_fs.root().and_then(|r| r.downcast::<gtk4::Window>().ok())
                {
                    if window.is_fullscreen() {
                        window.unfullscreen();
                    } else {
                        window.fullscreen();
                    }
                }
            });
        }

        right_panel.append(&mute_btn);
        right_panel.append(&volume_scale);
        right_panel.append(&speed_btn);
        right_panel.append(&audio_btn);
        right_panel.append(&sub_btn);
        right_panel.append(&chapters_btn);
        right_panel.append(&sources_btn);
        right_panel.append(&resize_btn);
        right_panel.append(&enh_btn);
        right_panel.append(&pip_btn);
        right_panel.append(&fs_btn);

        controls_row.append(&play_btn);
        controls_row.append(&rew_btn);
        controls_row.append(&fwd_btn);
        controls_row.append(&time_label);
        controls_row.append(&spacer);
        controls_row.append(&right_panel);
        bottom_bar.append(&controls_row);

        let bottom_revealer = Revealer::new();
        bottom_revealer.set_transition_type(RevealerTransitionType::Crossfade);
        bottom_revealer.set_transition_duration(200);
        bottom_revealer.set_reveal_child(true);
        bottom_revealer.set_valign(Align::End);
        bottom_revealer.set_child(Some(&bottom_bar));
        root.add_overlay(&bottom_revealer);

        // Auto-hide chrome and cursor. While any player menu (subtitles, audio, picture
        // enhancement, speed, chapters, aspect) is open the controls stay visible and the timer is
        // re-armed, so the menu can't vanish under the pointer after three seconds.
        {
            let popovers: Vec<Popover> = vec![
                speed_popover.clone(),
                audio_popover.clone(),
                sub_menu.popover().clone(),
                party_panel.popover().clone(),
                chapters_popover.clone(),
                resize_popover.clone(),
                enh_menu.popover().clone(),
            ];
            let timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
            let arm_slot: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
            let motion = EventControllerMotion::new();
            {
                let top = top_revealer.clone();
                let bottom = bottom_revealer.clone();
                let root_c = root.clone();
                let timer_c = timer.clone();
                let arm_c = arm_slot.clone();
                let popovers_c = popovers.clone();
                *arm_slot.borrow_mut() = Some(Rc::new(move || {
                    if let Some(id) = timer_c.borrow_mut().take() {
                        id.remove();
                    }
                    let (top, bottom, root_c, timer_c, timer_store, arm_c, popovers_c) = (
                        top.clone(),
                        bottom.clone(),
                        root_c.clone(),
                        timer_c.clone(),
                        timer_c.clone(),
                        arm_c.clone(),
                        popovers_c.clone(),
                    );
                    let id = glib::timeout_add_local_once(Duration::from_secs(3), move || {
                        // Clear before re-arming: removing the id of the source that is running
                        // right now panics in glib.
                        *timer_c.borrow_mut() = None;
                        if popovers_c.iter().any(|popover| popover.is_visible()) {
                            if let Some(arm) = arm_c.borrow().as_ref() {
                                arm();
                            }
                            return;
                        }
                        top.set_reveal_child(false);
                        bottom.set_reveal_child(false);
                        root_c.set_cursor_from_name(Some("none"));
                    });
                    *timer_store.borrow_mut() = Some(id);
                }));
            }
            {
                let top = top_revealer.clone();
                let bottom = bottom_revealer.clone();
                let root_c = root.clone();
                let arm_c = arm_slot.clone();
                motion.connect_motion(move |_, _, _| {
                    top.set_reveal_child(true);
                    bottom.set_reveal_child(true);
                    root_c.set_cursor_from_name(Some("default"));
                    if let Some(arm) = arm_c.borrow().as_ref() {
                        arm();
                    }
                });
            }
            root.add_controller(motion);
        }

        // Mouse wheel seeks: one notch is 10 s, up forward and down backward. Touchpads send
        // fractions of a notch, so accumulate them. Sliders and scrolled menus that handle the
        // wheel themselves keep it; anything else in the player seeks.
        {
            let command = on_command.clone();
            let pending = Rc::new(Cell::new(0.0f64));
            let wheel = EventControllerScroll::new(gtk4::EventControllerScrollFlags::VERTICAL);
            wheel.connect_scroll(move |_, _dx, dy| {
                // Some wheels report several units per notch; count at most one per event.
                let mut rest = pending.get() - dy.clamp(-1.0, 1.0);
                let mut seconds = 0.0;
                while rest >= 1.0 {
                    seconds += 10.0;
                    rest -= 1.0;
                }
                while rest <= -1.0 {
                    seconds -= 10.0;
                    rest += 1.0;
                }
                pending.set(rest);
                if seconds != 0.0 {
                    command(PlayerCommand::Seek { seconds, relative: true });
                }
                glib::Propagation::Stop
            });
            root.add_controller(wheel);
        }

        // Arrow keys must reach the player even when the timeline or volume slider has focus:
        // GtkRange consumes them. Only the arrows are captured; every other key stays in the
        // bubble phase below, so a focused button keeps its Space/Enter.
        {
            let command = on_command.clone();
            let last_snapshot = last_snapshot.clone();
            let arrows = EventControllerKey::new();
            arrows.set_propagation_phase(gtk4::PropagationPhase::Capture);
            arrows.connect_key_pressed(move |_, key, _, state| {
                let shift = state.contains(gdk4::ModifierType::SHIFT_MASK);
                match key {
                    gdk4::Key::Left => {
                        let seconds = if shift { -30.0 } else { -10.0 };
                        command(PlayerCommand::Seek { seconds, relative: true });
                        glib::Propagation::Stop
                    }
                    gdk4::Key::Right => {
                        let seconds = if shift { 30.0 } else { 10.0 };
                        command(PlayerCommand::Seek { seconds, relative: true });
                        glib::Propagation::Stop
                    }
                    gdk4::Key::Up => {
                        let volume = (last_snapshot.borrow().volume + 5.0).min(200.0);
                        command(PlayerCommand::SetVolume { volume });
                        glib::Propagation::Stop
                    }
                    gdk4::Key::Down => {
                        let volume = (last_snapshot.borrow().volume - 5.0).max(0.0);
                        command(PlayerCommand::SetVolume { volume });
                        glib::Propagation::Stop
                    }
                    _ => glib::Propagation::Proceed,
                }
            });
            root.add_controller(arrows);
        }

        // Keyboard (same shortcuts as the web player).
        {
            let key = EventControllerKey::new();
            let command = on_command.clone();
            let close = on_close.clone();
            let pip = on_pip.clone();
            let sources = on_sources.clone();
            let root_key = root.clone();
            let chapters = chapters_popover.clone();
            let chapters_button = chapters_btn.clone();
            let subs = sub_menu.clone();
            let last_snapshot = last_snapshot.clone();
            const SPEEDS: [f64; 9] = [0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 3.0, 4.0];
            key.connect_key_pressed(move |_, key, _, state| {
                let shift = state.contains(gdk4::ModifierType::SHIFT_MASK);
                match key {
                    gdk4::Key::space | gdk4::Key::Return | gdk4::Key::k | gdk4::Key::K => {
                        command(PlayerCommand::TogglePause);
                        glib::Propagation::Stop
                    }
                    gdk4::Key::j | gdk4::Key::J => {
                        let seconds = if shift { -30.0 } else { -10.0 };
                        command(PlayerCommand::Seek { seconds, relative: true });
                        glib::Propagation::Stop
                    }
                    gdk4::Key::l | gdk4::Key::L => {
                        let seconds = if shift { 30.0 } else { 10.0 };
                        command(PlayerCommand::Seek { seconds, relative: true });
                        glib::Propagation::Stop
                    }
                    gdk4::Key::comma | gdk4::Key::less => {
                        command(PlayerCommand::SetPaused { paused: true });
                        command(PlayerCommand::FrameStep { back: true });
                        glib::Propagation::Stop
                    }
                    gdk4::Key::period | gdk4::Key::greater => {
                        command(PlayerCommand::SetPaused { paused: true });
                        command(PlayerCommand::FrameStep { back: false });
                        glib::Propagation::Stop
                    }
                    gdk4::Key::m | gdk4::Key::M => {
                        let mute = !last_snapshot.borrow().mute;
                        command(PlayerCommand::SetMute { mute });
                        glib::Propagation::Stop
                    }
                    gdk4::Key::s | gdk4::Key::S => {
                        subs.popup();
                        glib::Propagation::Stop
                    }
                    gdk4::Key::c | gdk4::Key::C => {
                        if chapters_button.is_visible() {
                            chapters.popup();
                        }
                        glib::Propagation::Stop
                    }
                    gdk4::Key::e | gdk4::Key::E => {
                        sources();
                        glib::Propagation::Stop
                    }
                    gdk4::Key::p | gdk4::Key::P => {
                        pip();
                        glib::Propagation::Stop
                    }
                    gdk4::Key::f | gdk4::Key::F | gdk4::Key::F11 => {
                        if let Some(window) =
                            root_key.root().and_then(|r| r.downcast::<gtk4::Window>().ok())
                        {
                            if window.is_fullscreen() {
                                window.unfullscreen();
                            } else {
                                window.fullscreen();
                            }
                        }
                        glib::Propagation::Stop
                    }
                    gdk4::Key::Escape => {
                        let window = root_key.root().and_then(|r| r.downcast::<gtk4::Window>().ok());
                        if let Some(window) = window.filter(|window| window.is_fullscreen()) {
                            window.unfullscreen();
                        } else {
                            close();
                        }
                        glib::Propagation::Stop
                    }
                    other => {
                        let name = other.name().map(|name| name.to_string()).unwrap_or_default();
                        if let Some(digit) = name.chars().next().and_then(|c| c.to_digit(10)) {
                            let duration = last_snapshot.borrow().duration;
                            if duration > 0.0 {
                                command(PlayerCommand::Seek {
                                    seconds: duration * digit as f64 / 10.0,
                                    relative: false,
                                });
                                return glib::Propagation::Stop;
                            }
                        }
                        if name == "less" || name == "greater" {
                            let current = last_snapshot.borrow().speed;
                            let at = SPEEDS
                                .iter()
                                .position(|speed| (speed - current).abs() < 0.01)
                                .unwrap_or(2);
                            let next = if name == "less" {
                                at.saturating_sub(1)
                            } else {
                                (at + 1).min(SPEEDS.len() - 1)
                            };
                            command(PlayerCommand::SetSpeed { speed: SPEEDS[next] });
                            return glib::Propagation::Stop;
                        }
                        glib::Propagation::Proceed
                    }
                }
            });
            root.add_controller(key);
        }

        let widget = Self {
            root: root.clone(),
            gl_area,
            title_label,
            play_btn,
            timeline,
            time_label,
            volume_scale,
            mute_btn,
            speed_btn,
            audio_delay_label,
            sub_delay_ms,
            audio_delay_ms,
            sync_progress,
            syncing,
            sub_menu: sub_menu.clone(),
            party_btn,
            party_panel,
            enh_menu,
            skip_btn,
            skip_target,
            skip_segments,
            spinner,
            error_label,
            audio_list,
            chapters_btn,
            chapters_popover,
            chapters_list,
            last_chapters,
            last_snapshot: last_snapshot.clone(),
            stats_label,
            p2p_line,
            next_btn,
            next_action,
            next_autoplay,
            next_fired,
            auto_skip,
            last_auto_skip,
            gl_ctx,
            gl,
            pending,
            snapshots,
            last_tracks,
            seeking,
            is_muted,
            needs_render,
            diag_pixels,
            on_command,
            on_close,
        };

        // The sink's receiver is drained on the GTK thread.
        {
            let this = widget.clone();
            glib::timeout_add_local(Duration::from_millis(100), move || {
                let mut latest = None;
                if let Some(receiver) = this.snapshots.borrow().as_ref() {
                    while let Ok(snapshot) = receiver.try_recv() {
                        latest = Some(snapshot);
                    }
                }
                if let Some(snapshot) = latest {
                    this.update_snapshot(&snapshot);
                }
                glib::ControlFlow::Continue
            });
        }

        widget
    }

    pub fn set_title(&self, title: &str) {
        self.title_label.set_text(title);
    }

    /// Subtitle appearance from the active profile, shown by the menu's "ضبط" tab.
    pub fn set_subtitle_settings(&self, settings: SubtitleSettings) {
        self.sub_menu.set_settings(settings);
    }

    /// Wanted languages put first in the subtitle list.
    pub fn set_preferred_languages(&self, preferred: Vec<String>) {
        self.sub_menu.set_preferred_languages(preferred);
    }

    /// Subtitles offered by the addons of the current session.
    pub fn set_subtitle_choices(&self, choices: Vec<SubtitleChoice>) {
        self.sub_menu.set_addon_choices(choices);
    }

    pub fn set_subtitle_search_status(&self, text: &str) {
        self.sub_menu.set_search_status(text);
    }

    pub fn clear_subtitle_menu(&self) {
        self.sub_menu.set_addon_choices(Vec::new());
        self.sub_menu.set_search_status("");
        self.sub_menu.set_sync_status("");
        self.sub_menu.set_delay(0);
    }

    /// `NUVIO_GTK_DIAG=1` only: read the next rendered frame back from the GL buffer and log its
    /// luminance. Called ~2 s after load so mpv has a decoded frame to show.
    pub fn set_next_episode(
        &self,
        label: Option<String>,
        action: Option<Rc<dyn Fn()>>,
        autoplay: bool,
    ) {
        self.next_fired.set(false);
        *self.next_action.borrow_mut() = action;
        self.next_autoplay.set(autoplay);
        match label {
            Some(label) => {
                self.next_btn.set_label(&format!("{label} ›"));
                self.next_btn.set_visible(false);
            }
            None => {
                self.next_btn.set_visible(false);
                *self.next_action.borrow_mut() = None;
            }
        }
    }

    pub fn set_auto_skip(&self, kinds: Vec<Kind>) {
        *self.auto_skip.borrow_mut() = kinds;
    }

    pub fn set_skip_segments(&self, segments: Vec<Segment>) {
        *self.skip_segments.borrow_mut() = segments;
        self.skip_btn.set_visible(false);
        self.skip_target.set(None);
    }

    pub fn set_sync_running(&self, running: bool) {
        self.syncing.set(running);
        self.sync_progress.set_visible(running);
        if running {
            self.sync_progress.set_fraction(0.0);
        }
    }

    pub fn set_sync_progress(&self, value: f64) {
        self.sync_progress.set_fraction(value.clamp(0.0, 1.0));
    }

    pub fn set_sync_status(&self, text: &str) {
        self.sub_menu.set_sync_status(text);
    }

    pub fn set_party_view(&self, view: &PartyPanelView) {
        self.party_panel.set_view(view);
    }

    pub fn set_party_unread(&self, unread: usize) {
        if unread > 0 {
            self.party_btn.set_label(&format!("{} ({unread})", t("حفلة مشاهدة")));
        } else {
            self.party_btn.set_label(&t("حفلة مشاهدة"));
        }
    }

    pub fn popup_party(&self) {
        self.party_panel.popup();
    }

    pub fn close_party_panel(&self) {
        self.party_panel.popdown();
    }

    pub fn party_panel_visible(&self) -> bool {
        self.party_panel.is_visible()
    }

    pub fn probe_frame(&self) {
        if std::env::var_os("NUVIO_GTK_DIAG").is_some() {
            self.diag_pixels.set(true);
        }
        self.gl_area.queue_render();
    }

    pub fn push_snapshots(&self, receiver: mpsc::Receiver<PlayerSnapshot>) {
        *self.snapshots.borrow_mut() = Some(receiver);
    }

    /// Must be called after the flow page is visible and the widget is realized.
    pub fn attach_mpv(
        &self,
        lib: PathBuf,
        handle: *mut c_void,
        on_ready: impl FnOnce() + 'static,
    ) {
        *self.pending.borrow_mut() = Some(PendingAttach {
            lib,
            handle,
            on_ready: Box::new(on_ready),
        });
        if self.gl_area.is_realized() {
            if let Some(pending) = self.pending.borrow_mut().take() {
                attach_now(
                    &self.gl_area,
                    &self.gl,
                    &self.gl_ctx,
                    &self.needs_render,
                    &self.error_label,
                    pending,
                );
            }
        }
    }

    pub fn detach_mpv(&self) {
        if self.gl_area.is_realized() {
            let _ = self.gl_area.make_current();
        }
        *self.pending.borrow_mut() = None;
        *self.gl_ctx.borrow_mut() = None;
        *self.gl.borrow_mut() = None;
    }

    fn update_snapshot(&self, snapshot: &PlayerSnapshot) {
        *self.last_snapshot.borrow_mut() = snapshot.clone();
        self.refresh_stats();
        if self.last_chapters.borrow().as_slice() != snapshot.chapters.as_slice() {
            *self.last_chapters.borrow_mut() = snapshot.chapters.clone();
            self.rebuild_chapters();
        }
        self.play_btn.set_icon_name(if snapshot.paused {
            "media-playback-start-symbolic"
        } else {
            "media-playback-pause-symbolic"
        });

        if snapshot.duration > 0.0 {
            self.timeline.set_range(0.0, snapshot.duration);
            if !self.seeking.get() {
                self.timeline.set_value(snapshot.time_pos.min(snapshot.duration));
            }
            self.time_label.set_text(&format!(
                "{} / {}",
                format_time(snapshot.time_pos),
                format_time(snapshot.duration)
            ));
        }

        self.update_skip(snapshot);
        if self.next_action.borrow().is_some() {
            let near_end = snapshot.ended
                || (snapshot.duration > 0.0
                    && snapshot.time_pos > 0.0
                    && snapshot.time_pos >= snapshot.duration - 60.0);
            self.next_btn.set_visible(near_end);
            if snapshot.ended && self.next_autoplay.get() && !self.next_fired.get() {
                self.next_fired.set(true);
                let action = self.next_action.borrow().clone();
                glib::timeout_add_seconds_local_once(2, move || {
                    if let Some(action) = action {
                        action();
                    }
                });
            }
        }
        self.speed_btn.set_label(&format_speed(snapshot.speed));
        self.sub_menu.update(snapshot);
        self.enh_menu.update(snapshot);
        if self.sub_delay_ms.get() != snapshot.sub_delay_ms {
            self.sub_delay_ms.set(snapshot.sub_delay_ms);
        }
        if self.audio_delay_ms.get() != snapshot.audio_delay_ms {
            self.audio_delay_ms.set(snapshot.audio_delay_ms);
            self.audio_delay_label
                .set_text(&crate::gtk_ui::i18n::t_fmt("تأخير الصوت: {} ms", &[format!("{}", snapshot.audio_delay_ms)]));
        }

        self.is_muted.set(snapshot.mute);
        self.mute_btn.set_icon_name(if snapshot.mute || snapshot.volume == 0.0 {
            "audio-volume-muted-symbolic"
        } else {
            "audio-volume-high-symbolic"
        });
        if (self.volume_scale.value() - snapshot.volume).abs() > 0.5 {
            self.volume_scale.set_value(snapshot.volume);
        }

        self.spinner
            .set_visible(snapshot.buffering && snapshot.loaded && snapshot.error.is_none());
        if self.spinner.is_visible() {
            self.spinner.start();
        } else {
            self.spinner.stop();
        }

        if let Some(error) = snapshot.error.as_deref() {
            self.error_label.set_text(&crate::gtk_ui::i18n::localize(error));
            self.error_label.set_visible(true);
        } else {
            self.error_label.set_visible(false);
        }

        if self.last_tracks.borrow().as_slice() != snapshot.tracks.as_slice() {
            *self.last_tracks.borrow_mut() = snapshot.tracks.clone();
            self.rebuild_tracks();
        }
    }

    pub fn set_p2p_status(&self, line: Option<String>) {
        *self.p2p_line.borrow_mut() = line;
        self.refresh_stats();
    }

    fn refresh_stats(&self) {
        let snapshot = self.last_snapshot.borrow().clone();
        let mut text = crate::gtk_ui::i18n::t_fmt("fps: {}\nالإطارات المسقطة: {}\nالترميز: {}\nالكوديك: {}\n{}×{}\nالتخزين المؤقت: {}s\nالتزامن الصوتي: {}s", &[format!("{:.2}", snapshot.fps), format!("{}", snapshot.dropped_frames), format!("{}", snapshot.hwdec_current.as_deref().unwrap_or("—")), format!("{}", snapshot.video_codec.as_deref().unwrap_or("—")), format!("{}", snapshot.width), format!("{}", snapshot.height), format!("{:.1}", snapshot.cache_seconds), format!("{:.3}", snapshot.av_sync)]);
        if let Some(line) = self.p2p_line.borrow().as_ref() {
            text.push_str("\n");
            text.push_str(line);
        }
        self.stats_label.set_text(&text);
    }

    fn update_skip(&self, snapshot: &PlayerSnapshot) {
        let current = snapshot.time_pos;
        let found = self
            .skip_segments
            .borrow()
            .iter()
            .find(|segment| current >= segment.start - 1.5 && current < segment.end)
            .cloned();
        match found {
            Some(segment) => {
                let auto = self
                    .auto_skip
                    .borrow()
                    .iter()
                    .any(|kind| *kind == segment.kind);
                if auto && (self.last_auto_skip.get() - segment.start).abs() > 0.5 {
                    self.last_auto_skip.set(segment.start);
                    (self.on_command)(PlayerCommand::Seek {
                        seconds: segment.end,
                        relative: false,
                    });
                    self.skip_btn.set_visible(false);
                    self.skip_target.set(None);
                    return;
                }
                let label = match segment.kind {
                    Kind::Intro => t("تخطي المقدمة"),
                    Kind::Recap => t("تخطي الموجز"),
                    Kind::Outro => t("تخطي النهاية"),
                    Kind::MovieCredits => t("تخطي الاعتمادات"),
                    Kind::PostCredits => t("تخطي المشهد الإضافي"),
                };
                self.skip_btn.set_label(&format!("{label} ›"));
                self.skip_target.set(Some(segment.end));
                self.skip_btn.set_visible(true);
            }
            None => {
                self.skip_btn.set_visible(false);
                self.skip_target.set(None);
            }
        }
    }

    fn rebuild_chapters(&self) {
        clear_box(&self.chapters_list);
        let chapters = self.last_chapters.borrow().clone();
        self.chapters_btn.set_visible(!chapters.is_empty());
        for chapter in chapters {
            let label = format!("{}  ·  {}", format_time(chapter.time), chapter.title);
            let button = Button::with_label(&label);
            button.add_css_class("track-row");
            let command = self.on_command.clone();
            let time = chapter.time;
            button.connect_clicked(move |_| {
                command(PlayerCommand::Seek { seconds: time, relative: false });
            });
            self.chapters_list.append(&button);
        }
    }

    fn rebuild_tracks(&self) {
        clear_box(&self.audio_list);
        let tracks = self.last_tracks.borrow().clone();
        let command = self.on_command.clone();
        for track in tracks.iter().filter(|track| track.kind == "audio") {
            let button = track_button(track);
            let command = command.clone();
            let id = track.id.to_string();
            button.connect_clicked(move |_| {
                command(PlayerCommand::SetAudioTrack { id: id.clone() })
            });
            self.audio_list.append(&button);
        }
    }
}

fn track_button(track: &Track) -> Button {
    let title = track
        .title
        .clone()
        .or_else(|| track.lang.clone())
        .unwrap_or_else(|| format!("#{}", track.id));
    let label = if track.selected {
        format!("✓ {title}")
    } else {
        title
    };
    let button = Button::with_label(&label);
    button.add_css_class("track-row");
    button
}

fn clear_box(list: &GtkBox) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
}

fn attach_now(
    area: &GLArea,
    gl: &Rc<RefCell<Option<glow::Context>>>,
    gl_ctx: &Rc<RefCell<Option<MpvGlContext>>>,
    needs_render: &Arc<AtomicBool>,
    error_label: &Label,
    pending: PendingAttach,
) {
    if let Some(error) = area.error() {
        eprintln!("[gtk4] GL area error: {error}");
        error_label.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر تهيئة OpenGL: {}", &[format!("{}", error)]));
        error_label.set_visible(true);
        return;
    }
    area.make_current();
    let glow_context =
        unsafe { glow::Context::from_loader_function(|name| gl_loader::get_proc_address(name) as *const _) };
    unsafe {
        eprintln!(
            "[gtk4] GL renderer: {} | {}",
            glow_context.get_parameter_string(glow::RENDERER),
            glow_context.get_parameter_string(glow::VERSION)
        );
    }
    *gl.borrow_mut() = Some(glow_context);

    match MpvGlContext::new(&pending.lib, pending.handle, gl_loader::get_proc_address) {
        Ok(mut context) => {
            let flag = needs_render.clone();
            context.set_update_callback(move || {
                flag.store(true, Ordering::Release);
            });
            *gl_ctx.borrow_mut() = Some(context);
            eprintln!("[gtk4] mpv render context ready");
            (pending.on_ready)();
            area.queue_render();
        }
        Err(error) => {
            eprintln!("[gtk4] mpv render context failed: {error}");
            error_label.set_text(&crate::gtk_ui::i18n::t_fmt("تعذّر تشغيل mpv: {}", &[format!("{}", error)]));
            error_label.set_visible(true);
        }
    }
}

/// One-shot check that the frame mpv rendered really reached the GL framebuffer: samples the
/// colour buffer and prints mean luminance plus a top/bottom split (flip detection).
fn diagnostic_pixels(gl: &glow::Context, fbo: i32, width: i32, height: i32) {
    let previous = unsafe { gl.get_parameter_i32(glow::READ_FRAMEBUFFER_BINDING) };
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    unsafe {
        gl.bind_framebuffer(
            glow::READ_FRAMEBUFFER,
            std::num::NonZeroU32::new(fbo as u32).map(glow::NativeFramebuffer),
        );
        gl.read_pixels(
            0,
            0,
            width,
            height,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelPackData::Slice(Some(&mut pixels)),
        );
        gl.bind_framebuffer(
            glow::READ_FRAMEBUFFER,
            std::num::NonZeroU32::new(previous as u32).map(glow::NativeFramebuffer),
        );
    }
    let error = unsafe { gl.get_error() };
    let mut sum = 0u64;
    let mut bright = 0u64;
    let mut top = 0u64;
    let mut bottom = 0u64;
    let mut count = 0u64;
    for y in (0..height).step_by(4) {
        for x in (0..width).step_by(4) {
            let index = ((y * width + x) * 4) as usize;
            let luma = (pixels[index] as u64 * 299
                + pixels[index + 1] as u64 * 587
                + pixels[index + 2] as u64 * 114)
                / 1000;
            if luma > 16 {
                bright += 1;
            }
            sum += luma;
            if y < height / 2 {
                top += luma;
            } else {
                bottom += luma;
            }
            count += 1;
        }
    }
    eprintln!(
        "[gtk4][diag] frame {width}x{height} mean_luma={:.1} bright={:.1}% top/bottom={}/{} gl_error=0x{error:x}",
        sum as f64 / count.max(1) as f64,
        bright as f64 * 100.0 / count.max(1) as f64,
        top / count.max(1),
        bottom / count.max(1),
    );
}

fn format_speed(speed: f64) -> String {
    let text = format!("{speed:.2}");
    format!("{}×", text.trim_end_matches('0').trim_end_matches('.'))
}

/// "− 100 ms   تأخير الترجمة: 0 ms   + 100 ms" row used by the audio and subtitle menus.
fn delay_row(label: &Label, adjust: impl Fn(i64) + 'static) -> GtkBox {
    let row = GtkBox::new(Orientation::Horizontal, 6);
    row.add_css_class("delay-row");
    let adjust = Rc::new(adjust);
    let minus = Button::with_label("−100 ms");
    minus.add_css_class("pc-btn");
    {
        let adjust = adjust.clone();
        minus.connect_clicked(move |_| adjust(-100));
    }
    let plus = Button::with_label("+100 ms");
    plus.add_css_class("pc-btn");
    {
        let adjust = adjust.clone();
        plus.connect_clicked(move |_| adjust(100));
    }
    label.set_hexpand(true);
    label.set_halign(Align::Center);
    row.append(&minus);
    row.append(label);
    row.append(&plus);
    row
}

fn format_time(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;
    if hours > 0 {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}
