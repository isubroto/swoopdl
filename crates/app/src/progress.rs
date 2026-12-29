//! The per-download progress dialog, painted to IDM 6.42's pixels
//! (notes/ui-spec/progress-dialog.md). Coordinates are client pixels from the spec.

use egui::{Color32, Pos2, Ui, ViewportBuilder, ViewportId, vec2};
use sdl_engine::Snapshot;
use sdl_engine::download::ConnStatus;

use crate::dialogs::display_path;
use crate::model::{self, Item, Status, size3};
use crate::palette::SpeedPanel;
// Laid out in English pixels: `fill` and `px` make each one where it is on screen (bars fill
// from the right in a right-to-left interface), `text` starts at an English pen.
use crate::winui::{self, ButtonKind, fill_l as fill, px_l as px, r, text};

use crate::winui::caption::CaptionButton;

mod history;
mod telemetry;

use history::SpeedHistory;

const COMPACT_SIZE: [f32; 2] = [416.0, 143.0];
const FULL_WIDTH: f32 = 548.0;

/// The drawn title bar's height (#63): Windows only, where the frame is ours
/// (win32::progress_frame); Linux and macOS keep the system's decorations, which take no buttons
/// of ours (Wayland even places them itself), so the hide button sits in the tab row there.
const TITLE_H: f32 = if cfg!(windows) {
    crate::winui::caption::CAPTION_H
} else {
    0.0
};

/// The frame applied to a progress window (Windows): its client size, pixels per point × 1000
/// and its system menu's "Hide to the notification area" (translated, when there is one).
type Framed = Option<String>;

/// The window's title: IDM truncates the percentage in it (44.51 % → "44%"); without a size to
/// take a share of, only the name. The name keeps its own direction (an Arabic one doesn't pull
/// the percentage after it).
fn window_title(frac: Option<f64>, name: &str) -> String {
    let name = crate::i18n::isolate(name);
    match frac {
        Some(f) => format!("{}% {name}", (f * 100.0).floor() as u32),
        None => name,
    }
}

/// The title bar's buttons, from the window's end: Close, Maximize (greyed: a fixed size, as
/// IDM's), Minimize, and with a tray our "hide to the notification area". None where the system
/// draws the title bar.
fn caption_buttons(tray: bool) -> Vec<(CaptionButton, bool)> {
    if !cfg!(windows) {
        return Vec::new();
    }
    let mut b = vec![
        (CaptionButton::Close, true),
        (CaptionButton::Maximize, false),
        (CaptionButton::Minimize, true),
    ];
    if tray {
        b.push((CaptionButton::ToTray, true));
    }
    b
}

/// The title bar where it's ours (Windows), `width` points wide at `o`; the button pressed. Where
/// its buttons and icon are goes to the window's hit test (win32::set_caption_hits), in client
/// pixels, each frame (`hwnd`: the window, once its frame is applied).
fn draw_caption(
    ui: &mut Ui,
    o: Pos2,
    width: f32,
    title: &str,
    buttons: &[(CaptionButton, bool)],
    hwnd: Option<isize>,
) -> Option<CaptionButton> {
    if !cfg!(windows) {
        return None;
    }
    // The one drawn title bar of every window (dialogs.rs), with its hit test.
    crate::dialogs::drawn_title(ui, o, width, title, buttons, hwnd)
}

/// A greyed label (the limits' captions while off).
fn disabled() -> Color32 {
    crate::theme::colors().progress_label_disabled
}

/// The segment / piece bar's 13 rows, top to bottom: (not here yet, here, a connection's
/// start), from the theme (IDM's gradients in the classic look; its dark variant dims the
/// "not here yet" rows, a bright white strip in the dark window).
fn seg_rows() -> impl Iterator<Item = (Color32, Color32, Color32)> {
    let s = &crate::theme::colors().segments;
    (0..13).map(|i| (s.missing[i], s.done[i], s.start[i]))
}

fn themed_connections() -> bool {
    crate::theme::layout().connection_cards
}

fn progress_canvas(minimum: [f32; 2], viewport: egui::Vec2) -> ([f32; 2], f32) {
    let vertical_bar = viewport.y + 0.5 < minimum[1];
    let width = viewport.x
        - if vertical_bar {
            crate::scrollbar::THICK
        } else {
            0.0
        };
    (
        [minimum[0].max(width), minimum[1].max(viewport.y)],
        (viewport.y - minimum[1]).max(0.0),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Status,
    Limiter,
    Completion,
}

impl Progress {
    /// Open on a tab by its English name in lower case: a top tab ("status", "limit", "done") or
    /// a torrent's details tab ("peers"; /show progress:peers, for the docs' screenshots and the
    /// fit audit), or the Fluent compact view ("compact"). A top tab hidden with "Hide tab" comes back.
    pub fn show_tab(&mut self, name: &str) {
        if name == "compact" {
            self.compact = true;
            return;
        }
        let top = match name {
            "status" => Some(Tab::Status),
            "limit" => Some(Tab::Limiter),
            "done" => Some(Tab::Completion),
            _ => None,
        };
        if let Some(t) = top {
            self.compact = false;
            self.hidden_tabs.retain(|h| *h != t);
            self.tab = t;
            return;
        }
        let tab = match name {
            "files" => TTab::Files,
            "peers" => TTab::Peers,
            "trackers" => TTab::Trackers,
            "pieces" => TTab::Pieces,
            "general" => TTab::General,
            _ => return,
        };
        self.compact = false;
        self.ttab = tab;
        self.details = true;
    }
}

/// A torrent's details tabs (M15, D-014), in the place of the connections table.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TTab {
    Files,
    Peers,
    Trackers,
    Pieces,
    General,
}

/// Why "Hang up modem when done" is greyed off Windows.
pub const NO_DIAL_UP: &str = crate::i18n::mark("This system has no dial-up connections to hang up");

pub struct Progress {
    pub id: u64,
    details: bool,
    compact: bool,
    focus_view_toggle: bool,
    speed_history: SpeedHistory,
    tab: Tab,
    /// Tabs taken off the strip with their "Hide tab" button (#326), for this window.
    hidden_tabs: Vec<Tab>,
    ttab: TTab,
    limiter: bool,
    /// KBytes/sec typed on the Speed Limiter tab.
    limit_kb: String,
    /// The tab has been initialised from the download's current limit.
    limit_init: bool,
    /// A limit change to report to the app (`Action::Limit`), and whether to remember it.
    pending_limit: Option<(Option<u64>, bool)>,
    remember: bool,
    /// A torrent's own upload limit on the Speed Limiter tab: on, and its KBytes/sec box.
    up_on: bool,
    up_kb: String,
    /// An upload limit change to report (`Action::UploadLimit`).
    pending_upload: Option<Option<u64>>,
    /// Files ticked or unticked in a torrent's Files tab, to report (`Action::Choose`).
    pending_choose: Option<Action>,
    show_complete: bool,
    /// Torrent settings' "Keep sharing torrents after they finish" (the General tab says so).
    pub keep_sharing: bool,
    /// The torrent session (the app's), for a finished torrent still shared without a `Run`:
    /// its tabs read the session directly.
    pub host: Option<crate::torrents::Host>,
    /// Hidden in the notification area (#63): not shown, its tab and choices kept for when it
    /// comes back (the tray's "Downloads in progress", or the download double-clicked).
    pub hidden: bool,
    /// A tray shows SDL's icon, so the window can be hidden there (set by the app each frame).
    pub tray: bool,
    /// Options → General → "Minimize to the notification area": Minimize hides it there too.
    pub minimize_to_tray: bool,
    /// Options on completion, used when "Show download complete dialog" is off.
    hang_up: bool,
    exit: bool,
    turn_off_on: bool,
    turn_off: usize,
    force: bool,
}

pub enum Action {
    None,
    Pause,
    Resume,
    /// Stop the download and close the dialog.
    Cancel,
    /// Set this download's speed limit (bytes/s, None = off).
    /// This download's limit (None: unlimited); `true`: remember it for the file.
    Limit(Option<u64>, bool),
    /// A torrent's own upload limit (bytes/s, None: off), kept with it (`TorrentSpec`).
    UploadLimit(Option<u64>),
    /// A torrent's files to download from now on (#39, its Files tab): indexes into its list,
    /// whether that is every file, and their size together.
    Choose {
        files: Vec<usize>,
        all: bool,
        size: u64,
    },
    /// Close the dialog, keep downloading.
    Close,
    /// Hide the dialog in the notification area, keep downloading (#63).
    Hide,
}

impl Progress {
    /// `show_complete`: Options' "Show download complete dialog", this file's first state.
    pub fn new(id: u64, show_complete: bool) -> Self {
        Progress {
            id,
            details: true,
            compact: crate::theme::layout().compact_progress,
            focus_view_toggle: false,
            speed_history: SpeedHistory::default(),
            tab: Tab::Status,
            hidden_tabs: Vec::new(),
            ttab: TTab::Files,
            limiter: false,
            limit_kb: "10".into(),
            limit_init: false,
            pending_limit: None,
            remember: false,
            up_on: false,
            up_kb: "50".into(),
            pending_upload: None,
            pending_choose: None,
            show_complete,
            keep_sharing: false,
            host: None,
            hidden: false,
            tray: false,
            minimize_to_tray: false,
            hang_up: false,
            exit: false,
            turn_off_on: false,
            turn_off: 0,
            force: false,
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, item: &Item, snap: Option<&Snapshot>) -> Action {
        crate::crash::window("progress");
        let frac = item.fraction();
        let title = window_title(frac, &item.file_name);
        let panel = crate::theme::layout().speed_panel;
        let show_telemetry = panel != SpeedPanel::Off;
        let show_history = panel == SpeedPanel::History;
        let modern = crate::dialogs::fluent_active();
        let compact = show_telemetry && self.compact;
        let now = ctx.input(|i| i.time);
        if show_history {
            let running = item.status == Status::Downloading;
            self.speed_history
                .observe(now, running.then(|| item.rate()));
            if !compact && !self.speed_history.samples.is_empty() {
                ctx.request_repaint_after(std::time::Duration::from_secs(1));
            }
        }
        // Fluent separates the tab navigation from the status surface. Reserve actual
        // client height for the shifted controls, rather than painting tabs over data.
        let fluent_drop = if modern { 48.0 } else { 0.0 };
        let header_height = if show_telemetry {
            telemetry::header_height(show_history)
        } else {
            0.0
        };
        let content = if self.details {
            let extra = if item.torrent.is_none() && themed_connections() {
                20.0
            } else {
                0.0
            };
            [FULL_WIDTH, 412.0 + torrent_drop(item) + fluent_drop + extra]
        } else {
            [FULL_WIDTH, 241.0 + fluent_drop]
        };
        let body = if compact {
            COMPACT_SIZE
        } else {
            [content[0], content[1] + header_height]
        };
        // Windows: the title bar is ours (#63), drawn in the client above IDM's layout, so the
        // hide button sits in it, left of Minimize, as in IDM. Elsewhere the system draws it.
        let client = [body[0], body[1] + TITLE_H];
        // As large as the screen allows at the interface size (#262): the rest scrolls.
        let shown = crate::dialogs::shown_size(ctx, client);
        let vid = ViewportId::from_hash_of(("progress", self.id));
        let buttons = caption_buttons(self.tray);
        let key = egui::Id::unique(("progress-pos", self.id));
        let title_now = title.clone();
        // Hidden until dialogs::keep_theme has given it its theme.
        let mut builder = crate::quiet(ViewportBuilder::default())
            .with_visible(false)
            .with_title(title)
            .with_inner_size(shown)
            .with_min_inner_size(crate::dialogs::shown_size(
                ctx,
                [body[0], TITLE_H + 235.0_f32.min(body[1])],
            ))
            .with_resizable(true)
            .with_icon(crate::app_icon())
            .with_maximize_button(false);
        let placement = if show_telemetry {
            shown
        } else {
            [548.0, 412.0]
        };
        if let Some(p) = crate::dialogs::place(ctx, key, placement) {
            builder = builder.with_position(p);
        }
        // Minimize hides it in the notification area when asked (and a tray can bring it back).
        let minimize_hides = self.tray && self.minimize_to_tray;
        // The window, once its frame is applied (Windows: its caption parts go to its hit test).
        let hwnd = ctx.data(|d| d.get_temp::<isize>(key.with("hwnd")));
        let action = ctx.show_viewport_immediate(vid, builder, |ui, _| {
            // Painted in the pass that closes it too (see dialogs::close_requested).
            let close = crate::dialogs::close_requested(ui);
            if !close && minimize_hides && ui.ctx().input(|i| i.viewport().minimized == Some(true))
            {
                return Action::Hide;
            }
            let action = egui::CentralPanel::no_frame()
                .frame(egui::Frame::new().fill(winui::BG()))
                .show(ui, |ui| {
                    let o = ui.max_rect().min;
                    // The window's width, laid out from the right in a right-to-left
                    // interface (the title bar; the layout under it has its own).
                    let width = ui.max_rect().width();
                    let _surface = winui::Surface::enter(o.x, o.x + width);
                    let caption = draw_caption(ui, o, width, &title_now, &buttons, hwnd);
                    // The layout under the title bar, scrolled when the window is smaller.
                    let below = egui::Rect::from_min_max(o + vec2(0.0, TITLE_H), ui.max_rect().max);
                    let mut rest = ui.new_child(egui::UiBuilder::new().max_rect(below));
                    let (body, extra_height) = progress_canvas(body, below.size());
                    let action = crate::dialogs::scroll(&mut rest, key, body, |ui, o| {
                        let _surface = winui::Surface::enter(o.x, o.x + body[0]);
                        if compact {
                            telemetry::paint_header(ui, o, body[0], item, true, None);
                            self.view_toggle(ui, o, body[0] - 17.0, 16.0, compact);
                            return self.compact_body(ui, o, item, frac, body[0], body[1]);
                        }
                        if show_telemetry {
                            telemetry::paint_header(
                                ui,
                                o,
                                body[0],
                                item,
                                false,
                                show_history.then_some((&self.speed_history, now)),
                            );
                            self.view_toggle(ui, o, body[0] - 35.0, 32.0, compact);
                        }
                        self.body(
                            ui,
                            o + vec2(0.0, header_height),
                            item,
                            snap,
                            frac,
                            (body[0], extra_height),
                        )
                    });
                    // The system menu's "Hide to the notification area" (Alt+Space).
                    #[cfg(windows)]
                    if let Some(h) = hwnd
                        && crate::win32::take_hide_asked(h)
                    {
                        return Action::Hide;
                    }
                    match caption {
                        Some(CaptionButton::Close) => Action::Close,
                        Some(CaptionButton::ToTray) => Action::Hide,
                        Some(CaptionButton::Minimize) if minimize_hides => Action::Hide,
                        Some(CaptionButton::Minimize) => {
                            ui.ctx()
                                .send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                            action
                        }
                        _ => action,
                    }
                })
                .inner;
            if close {
                return Action::Close;
            }
            // Escape hides the window (the download goes on), as the × does.
            if matches!(action, Action::None) && winui::escape_pressed(ui) {
                Action::Close
            } else {
                action
            }
        });
        let size_key = key.with("preferred-size");
        let previous = ctx.data_mut(|d| {
            let previous = d.get_temp::<[f32; 2]>(size_key);
            d.insert_temp(size_key, client);
            previous
        });
        if let Some(previous) = previous
            && previous != client
        {
            let current = ctx
                .input_for(vid, |i| i.viewport().inner_rect.map(|r| r.size()))
                .unwrap_or(vec2(shown[0], shown[1]));
            let size = if previous[0] == client[0] {
                [
                    current.x.max(client[0]),
                    (current.y + client[1] - previous[1]).max(client[1]),
                ]
            } else {
                client
            };
            let size = crate::dialogs::shown_size(ctx, size);
            ctx.send_viewport_cmd_to(
                vid,
                egui::ViewportCommand::InnerSize(vec2(size[0], size[1])),
            );
        }
        #[cfg(windows)]
        {
            let hide = buttons
                .iter()
                .any(|(b, _)| *b == CaptionButton::ToTray)
                .then(|| crate::i18n::t("Hide to the notification area").to_owned());
            if ctx.data(|d| d.get_temp::<Framed>(key.with("framed"))) != Some(hide.clone())
                && let Some(h) = crate::win32::drawn_frame(&title_now, true)
            {
                crate::win32::progress_hide_menu(h, hide.as_deref());
                ctx.data_mut(|d| {
                    d.insert_temp(key.with("framed"), hide);
                    d.insert_temp(key.with("hwnd"), h);
                });
            }
        }
        let closing = matches!(action, Action::Close | Action::Cancel | Action::Hide);
        crate::dialogs::keep_theme(
            ctx,
            vid,
            key,
            &title_now,
            crate::theme::dark_surface(),
            !closing,
        );
        let action = match (action, self.pending_limit.take()) {
            (Action::None, Some((limit, remember))) => Action::Limit(limit, remember),
            (a, _) => a,
        };
        // An upload change waits a frame when a download one goes first (one action a frame);
        // so does a change of files.
        let action = match action {
            Action::None => self
                .pending_upload
                .take()
                .map_or(Action::None, Action::UploadLimit),
            a => a,
        };
        let action = match action {
            Action::None => self.pending_choose.take().unwrap_or(Action::None),
            a => a,
        };
        if matches!(action, Action::Close | Action::Cancel) {
            crate::dialogs::forget_place(ctx, key);
        }
        // Gone (hidden keeps its place): the next window gets its thin frame again.
        if closing {
            #[cfg(windows)]
            if let Some(h) = hwnd {
                crate::win32::forget_caption(h);
            }
            ctx.data_mut(|d| {
                d.remove::<Framed>(key.with("framed"));
                d.remove::<[f32; 2]>(size_key);
                d.remove::<isize>(key.with("hwnd"));
            });
        }
        action
    }

    fn view_toggle(&mut self, ui: &mut Ui, o: Pos2, right: f32, top: f32, compact: bool) {
        let label = if compact {
            crate::i18n::mark("Full view")
        } else {
            crate::i18n::mark("Compact view")
        };
        let button_width = winui::button_fit_width(ui.painter(), label, 90.0, 116.0);
        let button = winui::button(
            ui,
            r(o, right - button_width, top, button_width, 28.0),
            label,
            ButtonKind::Normal,
            false,
            None,
        );
        if std::mem::take(&mut self.focus_view_toggle) {
            button.request_focus();
        }
        if button.clicked() {
            self.compact = !compact;
            self.focus_view_toggle = button.has_focus();
            ui.ctx().request_repaint();
        }
    }

    fn compact_body(
        &self,
        ui: &mut Ui,
        o: Pos2,
        item: &Item,
        frac: Option<f64>,
        width: f32,
        height: f32,
    ) -> Action {
        let controls_y = height - 41.0;
        let p = ui.painter().clone();
        let meter_y = height - 63.0;
        text(
            &p,
            o.x + 18.0,
            o.y + meter_y - 8.0,
            &downloaded_amount(item, frac),
            winui::TEXT(),
        );
        winui::transfer_meter(
            &p,
            r(o, 17.0, meter_y, width - 34.0, 10.0),
            frac.unwrap_or(0.0) as f32,
        );

        let (label, kind, pause_action) = pause_control(item, true);
        let (dismiss_label, dismiss_action) = dismiss_control(item);
        let buttons = winui::buttons_to_right(
            &p,
            width - 17.0,
            8.0,
            &[
                (
                    winui::widest_label(&p, &["Pause", "Resume", "Stop and save"]),
                    84.0,
                ),
                (dismiss_label, 77.0),
            ],
            145.0,
        );
        let pause = winui::button(
            ui,
            r(o, buttons[0].0, controls_y, buttons[0].1, 28.0),
            label,
            kind,
            false,
            None,
        );
        let dismiss = winui::button(
            ui,
            r(o, buttons[1].0, controls_y, buttons[1].1, 28.0),
            dismiss_label,
            ButtonKind::Normal,
            false,
            None,
        );
        let hide = self.tray
            && !cfg!(windows)
            && winui::to_tray_button(
                ui,
                r(o, 17.0, controls_y, 25.0, 28.0),
                "compact-progress-hide",
                crate::i18n::mark("Hide to the notification area"),
            )
            .clicked();
        if dismiss.clicked() {
            dismiss_action
        } else if pause.clicked() {
            pause_action
        } else if hide {
            Action::Hide
        } else {
            Action::None
        }
    }

    fn body(
        &mut self,
        ui: &mut Ui,
        o: Pos2,
        item: &Item,
        snap: Option<&Snapshot>,
        frac: Option<f64>,
        (width, extra_height): (f32, f32),
    ) -> Action {
        let p = ui.painter().clone();
        let page_growth = if self.details { 0.0 } else { extra_height };
        let hide = self.tabs(ui, o, width);
        // All page controls and their hitboxes move together; the extra 48-point band
        // prevents the tab strip, status card and progress bar from overlapping.
        let content_o = if crate::dialogs::fluent_active() {
            o + egui::vec2(0.0, 48.0)
        } else {
            o
        };
        let hide_tab = match self.tab {
            Tab::Status => {
                status_page(ui, content_o, item, snap, frac, width, page_growth);
                false
            }
            Tab::Limiter => self.limiter_page(ui, content_o, item),
            Tab::Completion => self.completion_page(ui, content_o, item),
        };
        if hide_tab {
            self.hide(self.tab);
            // The strip above was drawn with the tab still on it: draw the window again at once,
            // without showing this pass, so the tab goes in one step. A download's window
            // otherwise waits for its next timed repaint (250 ms while it downloads) on the old page.
            ui.ctx().request_discard("Hide tab");
            ui.ctx().request_repaint();
        }

        // Graphite Current: a noticeably thicker, single-colour transfer bar.
        // Keep the original compact meter and placement for Win and other themes.
        let (bar_y, bar_h) = if crate::theme::layout().flat_controls {
            (178.0, 20.0)
        } else {
            (180.0, 16.0)
        };
        winui::transfer_meter(
            &p,
            r(content_o, 17.0, bar_y + page_growth, width - 35.0, bar_h),
            frac.unwrap_or(0.0) as f32,
        );

        let mut action = if hide { Action::Hide } else { Action::None };
        let details_label = if self.details {
            crate::i18n::mark("<< Hide details")
        } else {
            crate::i18n::mark("Show details >>")
        };
        let other_tab = self.tab != Tab::Status;
        let kind = if crate::theme::layout().dialog_accents {
            // Match the flat Graphite Current action style shown in the approved design.
            ButtonKind::Accent
        } else if other_tab {
            ButtonKind::Default
        } else {
            ButtonKind::Normal
        };
        // The row as wide as its labels in this language need (#192), each laid out for the
        // longer of its labels so it keeps its size when they change; Cancel or Close stays at the
        // window's edge.
        let extra_width = width - 548.0;
        let controls_y = 206.0 + page_growth;
        let (dismiss_label, dismiss_action) = dismiss_control(item);
        let [details_at, pause_at, dismiss_at] = winui::button_row(
            &p,
            &[
                (
                    winui::widest_label(&p, &["<< Hide details", "Show details >>"]),
                    30.0,
                    138.0,
                ),
                (
                    winui::widest_label(&p, &["Pause", "Resume", "Stop and save"]),
                    311.0 + extra_width,
                    82.0,
                ),
                (dismiss_label, 422.0 + extra_width, 73.0),
            ],
            8.0,
            30.0,
            200.0,
        )[..] else {
            unreachable!("three buttons")
        };
        if winui::button(
            ui,
            r(
                content_o,
                details_at.0,
                controls_y,
                details_at.1,
                if crate::dialogs::fluent_active() {
                    28.0
                } else {
                    22.0
                },
            ),
            details_label,
            kind,
            false,
            None,
        )
        .clicked()
        {
            self.details = !self.details;
        }
        let (label, pkind, pause_action) = pause_control(item, crate::dialogs::fluent_active());
        if winui::button(
            ui,
            r(
                content_o,
                pause_at.0,
                controls_y,
                pause_at.1,
                if crate::dialogs::fluent_active() {
                    28.0
                } else {
                    22.0
                },
            ),
            label,
            pkind,
            false,
            None,
        )
        .clicked()
        {
            action = pause_action;
        }
        if winui::button(
            ui,
            r(
                content_o,
                dismiss_at.0,
                controls_y,
                dismiss_at.1,
                if crate::dialogs::fluent_active() {
                    28.0
                } else {
                    22.0
                },
            ),
            dismiss_label,
            ButtonKind::Normal,
            false,
            None,
        )
        .clicked()
        {
            action = dismiss_action;
        }

        if self.details && item.torrent.is_some() {
            self.torrent_details(
                ui,
                &p,
                content_o + egui::vec2(0.0, torrent_drop(item)),
                item,
                width,
                extra_height,
            );
        } else if self.details && themed_connections() {
            connection_details(ui, &p, content_o, item, snap, width, extra_height);
        } else if self.details {
            winui::text_in_window(
                ui,
                &p,
                content_o.x + 137.0,
                content_o.y + 242.0,
                crate::i18n::t("Start positions and download progress by connections"),
                winui::TEXT(),
            );
            segment_bar(&p, content_o, item, snap, width);
            connections(ui, &p, content_o, snap, width, extra_height);
        }
        action
    }

    /// Classic 3-D tabs over a raised page frame (spec "Tab strip"); with a tray, the "hide to
    /// the notification area" button at the row's end. True when that button is pressed.
    fn tabs(&mut self, ui: &mut Ui, o: Pos2, width: f32) -> bool {
        if crate::dialogs::fluent_active() {
            return self.fluent_tabs(ui, o, width);
        }
        // The shared tab strip (the torrent tabs' too): one look in both themes, one Tab stop with
        // the arrows, sized to the translated labels. It had two of its own (classic 3-D in dark).
        let tabs: Vec<(Tab, &str)> = [
            // i18n: tab title: how the download is going
            (Tab::Status, crate::i18n::mark("Download status")),
            // i18n: tab title: the tool that limits the download speed
            (Tab::Limiter, crate::i18n::mark("Speed Limiter")),
            // i18n: tab title: what happens when the download finishes
            (Tab::Completion, crate::i18n::mark("Options on completion")),
        ]
        .into_iter()
        .filter(|t| !self.hidden_tabs.contains(&t.0))
        .collect();
        let p = ui.painter().clone();
        let english: Vec<&str> = tabs.iter().map(|t| t.1).collect();
        // The hide button sits here where the system draws the title bar (Linux, macOS; on
        // Windows it's in ours); the tabs end before it (long translations shorten first).
        let tab_button = self.tray && !cfg!(windows);
        let right = width - if tab_button { 48.0 } else { 23.0 };
        let light: Vec<winui::LightTab> = winui::tab_row(&p, &english, 20.0, right, 2.0, 8.0)
            .into_iter()
            .zip(tabs.iter())
            .map(|((x0, x1, _), (_, label))| winui::LightTab {
                label,
                sel: (x0 - 2.0, x1 + 2.0),
                unsel: (x0, x1),
            })
            .collect();
        let current = tabs.iter().position(|t| t.0 == self.tab).unwrap_or(0);
        // The page: x 18..529, y 28..171 (tabs_light's pane starts 20 px under its top).
        if let Some(i) =
            winui::tabs_light(ui, o, r(o, 18.0, 8.0, width - 34.0, 165.0), &light, current)
        {
            self.tab = tabs[i].0;
        }
        self.tab_row_menu(ui, r(o, 18.0, 6.0, width - 34.0, 22.0));
        // SDL's (#63): IDM puts this in its title bar, which here is the system's own (it takes
        // no buttons of ours), so it sits at the tab row's end, over the page's corner.
        tab_button
            && winui::to_tray_button(
                ui,
                r(o, width - 41.0, 6.0, 22.0, 20.0),
                "progress-hide",
                // i18n: tooltip of a button in a download's progress window: hides the window to the notification area (system tray); the download goes on
                crate::i18n::mark("Hide to the notification area"),
            )
            .clicked()
    }

    /// The Fluent tab strip is distinct from the tab page. The legacy tabs_light painter
    /// paints a large page frame, which overlapped Fluent's status-card background.
    /// Click, keyboard arrow, Ctrl+Tab and context-menu commands remain available.
    fn fluent_tabs(&mut self, ui: &mut Ui, o: Pos2, width: f32) -> bool {
        let entries: Vec<(Tab, &str)> = [
            (Tab::Status, crate::i18n::mark("Download status")),
            (Tab::Limiter, crate::i18n::mark("Speed Limiter")),
            (Tab::Completion, crate::i18n::mark("Options on completion")),
        ]
        .into_iter()
        .filter(|entry| !self.hidden_tabs.contains(&entry.0))
        .collect();
        let p = ui.painter().clone();
        let c = crate::theme::colors();
        let labels: Vec<&str> = entries
            .iter()
            .map(|entry| crate::i18n::t(entry.1))
            .collect();
        let tab_button = self.tray && !cfg!(windows);
        let right = width - if tab_button { 48.0 } else { 28.0 };
        let positions = winui::tab_row(&p, &labels, 20.0, right, 9.0, 14.0);
        let current = entries
            .iter()
            .position(|entry| entry.0 == self.tab)
            .unwrap_or(0);
        let mut changed = None;
        let mut responses = Vec::with_capacity(entries.len());
        for (index, (x0, x1, label)) in positions.iter().enumerate() {
            let rc = r(o, *x0, 9.0, x1 - x0, 37.0);
            let resp = ui.interact(
                rc,
                egui::Id::unique(("fluent-progress-tab", self.id, index)),
                egui::Sense::click(),
            );
            winui::expose(
                &resp,
                egui::Role::Tab,
                labels[index],
                true,
                Some(current == index),
            );
            if resp.clicked() {
                changed = Some(index);
            }
            let active = current == index;
            let background = if active {
                c.menu_hot
            } else if resp.hovered() {
                c.egui_widget
            } else {
                c.egui_panel
            };
            p.rect_filled(rc, 8.0, background);
            if active {
                // Semantic active-tab marker: teal transfer, amber limiter,
                // and a violet completion preference tab. The tab rect and ID stay put.
                let fallback = if crate::theme::layout().dialog_accents {
                    match (crate::theme::dark_surface(), entries[index].0) {
                        (true, Tab::Status) => egui::Color32::from_rgb(101, 208, 202),
                        (false, Tab::Status) => egui::Color32::from_rgb(13, 114, 138),
                        (true, Tab::Limiter) => egui::Color32::from_rgb(243, 191, 110),
                        (false, Tab::Limiter) => egui::Color32::from_rgb(145, 94, 30),
                        (true, Tab::Completion) => egui::Color32::from_rgb(190, 172, 234),
                        (false, Tab::Completion) => egui::Color32::from_rgb(112, 84, 165),
                    }
                } else {
                    c.accent
                };
                let key = match entries[index].0 {
                    Tab::Status => "progress.status-accent",
                    Tab::Limiter => "progress.limiter-accent",
                    Tab::Completion => "progress.completion-accent",
                };
                p.rect_filled(
                    r(o, *x0 + 9.0, 43.0, (x1 - x0 - 18.0).max(0.0), 3.0),
                    1.5,
                    c.component_color(key, fallback),
                );
            }
            winui::text_font(
                &p,
                egui::FontId::proportional(13.0),
                o.x + *x0 + 13.0,
                o.y + 33.0,
                label,
                if active { winui::TEXT() } else { c.muted },
            );
            winui::show_focus(ui, &resp, rc.shrink(2.0));
            responses.push(resp);
        }
        if let Some(index) = winui::radio_keys(ui, &responses)
            .or_else(|| winui::tab_keys(ui, entries.len(), current))
        {
            changed = Some(index);
        }
        if let Some(index) = changed
            && let Some(entry) = entries.get(index)
        {
            self.tab = entry.0;
        }
        self.tab_row_menu(ui, r(o, 18.0, 8.0, width - 34.0, 40.0));
        // The Windows titlebar owns its tray button; elsewhere it remains on the tab row.
        tab_button
            && winui::to_tray_button(
                ui,
                r(o, width - 42.0, 10.0, 25.0, 30.0),
                "progress-hide",
                crate::i18n::mark("Hide to the notification area"),
            )
            .clicked()
    }

    /// The tab row's right-click menu (#326): "Show hidden tabs" puts back the tabs hidden in
    /// this window, greyed while none is. From the keyboard too, on the focused tab: Shift+F10
    /// or the Menu key.
    fn tab_row_menu(&mut self, ui: &Ui, row: egui::Rect) {
        use crate::chrome::{MenuEntry, MenuKind, PopupResult};
        let ctx = ui.ctx();
        let key = egui::Id::unique(("progress-tab-menu", self.id));
        let by_pointer = ui.input(|i| {
            i.pointer
                .secondary_clicked()
                .then(|| i.pointer.interact_pos())
                .flatten()
                .filter(|p| row.contains(*p))
        });
        let by_keys = || {
            let tab = ctx
                .memory(|m| m.focused())
                .and_then(|f| ctx.read_response(f))
                .map(|r| r.rect)
                .filter(|r| row.contains(r.center()))?;
            ui.input_mut(|i| {
                i.consume_key(egui::Modifiers::SHIFT, egui::Key::F10)
                    || i.consume_key(egui::Modifiers::NONE, egui::Key::Menu)
            })
            // Under the tab, from its leading edge (a menu's top-right in right to left).
            .then(|| {
                if winui::rtl() {
                    tab.right_bottom()
                } else {
                    tab.left_bottom()
                }
            })
        };
        if let Some(at) = by_pointer.or_else(by_keys) {
            ctx.data_mut(|d| d.insert_temp(key, at));
        }
        let Some(at) = ctx.data(|d| d.get_temp::<Pos2>(key)) else {
            return;
        };
        let entries = [MenuEntry::Item(
            // i18n: right-click menu of a download window's tab row: bring back the tabs taken off with "Hide tab"
            "&Show hidden tabs",
            (),
            !self.hidden_tabs.is_empty(),
            false,
        )];
        let id = format!("progress-tab-menu-{}", self.id);
        match crate::chrome::popup(ctx, MenuKind::Context, &id, at, &entries, &|_| None) {
            PopupResult::Open | PopupResult::Neighbor(_) => return,
            PopupResult::Chosen(()) => {
                self.show_hidden_tabs();
                ctx.request_repaint();
            }
            PopupResult::Dismissed => {}
        }
        ctx.data_mut(|d| d.remove::<Pos2>(key));
    }

    /// Puts every tab hidden with "Hide tab" back on the strip, in its own place.
    fn show_hidden_tabs(&mut self) {
        self.hidden_tabs.clear();
    }

    /// Takes `tab` off the strip (its "Hide tab" button, #326) and shows Download status, which
    /// has no such button and so always stays.
    fn hide(&mut self, tab: Tab) {
        if tab != Tab::Status && !self.hidden_tabs.contains(&tab) {
            self.hidden_tabs.push(tab);
        }
        self.tab = Tab::Status;
    }

    /// The Speed Limiter tab, live for this download. Returns true when "Hide tab" is pressed.
    fn limiter_page(&mut self, ui: &mut Ui, o: Pos2, item: &Item) -> bool {
        let p = ui.painter().clone();
        if !self.limit_init {
            if let Some(rate) = item.torrent.as_ref().and_then(|t| t.upload_limit) {
                self.up_on = true;
                self.up_kb = (rate / 1024).max(1).to_string();
            }
            if let Some(rate) = item.live.as_ref().and_then(|l| l.dl.speed_limit()) {
                self.limiter = true;
                self.limit_kb = (rate / 1024).max(1).to_string();
            }
            // A remembered limit: the box is ticked (and the limit shows even while stopped).
            if let Some(rate) = item.own_limit {
                self.limiter = true;
                self.limit_kb = (rate / 1024).max(1).to_string();
                self.remember = true;
            }
            self.limit_init = true;
        }
        text(
            &p,
            o.x + 33.0,
            o.y + 51.0,
            crate::i18n::t("Transfer rate"),
            winui::TEXT(),
        );
        let rate = if item.status == Status::Downloading {
            model::rate(item.rate())
        } else {
            String::new()
        };
        text(&p, o.x + 136.0, o.y + 51.0, &rate, winui::TEXT());
        let was_on = self.limiter;
        // A torrent's upload limit takes the right half (x 290): the download side's captions
        // stop before it.
        let torrent = item.torrent.is_some();
        winui::checkbox_until(
            ui,
            o + vec2(33.0, 64.0),
            &mut self.limiter,
            "Use Speed Limiter",
            true,
            torrent.then_some(286.0),
        );
        let label = if self.limiter {
            winui::TEXT()
        } else {
            disabled()
        };
        winui::fit(
            ui,
            &p,
            o.x + 33.0,
            o.y + 92.0,
            crate::i18n::t("Maximum download speed:"),
            label,
            o.x + if torrent { 284.0 } else { 525.0 },
            ("limit-label", self.id),
        );
        let rate_box = winui::edit_right(
            ui,
            r(o, 33.0, 100.0, 77.0, 23.0),
            &mut self.limit_kb,
            self.limiter,
        );
        self.limit_kb.retain(|c| c.is_ascii_digit());
        // A typed rate applies once typed (focus leaves, Enter), not at each digit (typing 100
        // would throttle to 1, then 10 KB/s on the way). A rate a screen reader or UI Automation
        // sets (Set value) applies at once: there is no typing to wait for, and often no focus
        // to leave, so it never applied.
        let typed = rate_box.lost_focus()
            || (rate_box.has_focus() && winui::enter_pressed(ui))
            || winui::value_set_by_assistive(&rate_box);
        // i18n: unit after an input box: kilobytes per second
        text(
            &p,
            o.x + 118.0,
            o.y + 113.0,
            crate::i18n::t("KBytes/sec"),
            label,
        );
        let remembered = self.remember;
        let remember_box = winui::checkbox(ui, o + vec2(33.0, 134.0), &mut self.remember, "", true);
        // Its caption is drawn apart (two lines, below): screen readers get it as its name.
        let name = format!(
            "{} {}",
            crate::i18n::t("Remember Speed Limiter settings for this file"),
            crate::i18n::t("on download stop/resume")
        );
        winui::expose(
            &remember_box,
            egui::Role::CheckBox,
            &name,
            true,
            Some(self.remember),
        );
        // Its caption is two lines drawn below; a click on them ticks it too.
        winui::caption_click(
            ui,
            r(o, 51.0, 127.0, 450.0, 27.0),
            "remember-limit",
            &mut self.remember,
            true,
        );
        // An empty or zero rate isn't "unlimited" while the box is ticked: the limit stays
        // as it was until a rate is typed.
        let kb: u64 = self.limit_kb.parse().unwrap_or(0);
        if (was_on != self.limiter || (self.limiter && typed) || remembered != self.remember)
            && !(self.limiter && kb == 0)
        {
            let limit = self.limiter.then_some(kb * 1024);
            self.pending_limit = Some((limit, self.remember));
        }
        text(
            &p,
            o.x + 51.0,
            o.y + 137.0,
            crate::i18n::t("Remember Speed Limiter settings for this file"),
            winui::TEXT(),
        );
        text(
            &p,
            o.x + 51.0,
            o.y + 150.0,
            crate::i18n::t("on download stop/resume"),
            winui::TEXT(),
        );
        if item.torrent.is_some() {
            self.upload_limit(ui, &p, o);
        }
        hide_tab(ui, o)
    }

    /// A torrent's own upload limit, right of the download one (#39): kept with the torrent,
    /// so it applies again whenever it runs or shares.
    fn upload_limit(&mut self, ui: &mut Ui, p: &egui::Painter, o: Pos2) {
        let was_on = self.up_on;
        winui::checkbox_until(
            ui,
            o + vec2(290.0, 64.0),
            &mut self.up_on,
            // i18n: a torrent's progress window, Speed Limiter tab: a limit for what this torrent sends to others
            "Limit uploading",
            true,
            Some(525.0),
        );
        let label = if self.up_on {
            winui::TEXT()
        } else {
            disabled()
        };
        winui::fit(
            ui,
            p,
            o.x + 290.0,
            o.y + 92.0,
            // i18n: a torrent's progress window, Speed Limiter tab: label above the upload speed box
            crate::i18n::t("Maximum upload speed:"),
            label,
            o.x + 525.0,
            ("upload-label", self.id),
        );
        let rate_box = winui::edit_right(
            ui,
            r(o, 290.0, 100.0, 77.0, 23.0),
            &mut self.up_kb,
            self.up_on,
        );
        self.up_kb.retain(|c| c.is_ascii_digit());
        let typed = rate_box.lost_focus()
            || (rate_box.has_focus() && winui::enter_pressed(ui))
            || winui::value_set_by_assistive(&rate_box);
        text(
            p,
            o.x + 375.0,
            o.y + 113.0,
            crate::i18n::t("KBytes/sec"),
            label,
        );
        let kb: u64 = self.up_kb.parse().unwrap_or(0);
        if (was_on != self.up_on || (self.up_on && typed)) && !(self.up_on && kb == 0) {
            self.pending_upload = Some(self.up_on.then_some(kb * 1024));
        }
    }

    /// Options on completion → "Show download complete dialog" for this file.
    pub fn shows_complete(&self) -> bool {
        self.show_complete
    }

    /// Options on completion's other settings, when they apply (the complete dialog is off).
    pub fn when_done(&self) -> Option<crate::queue::WhenDone> {
        (!self.show_complete).then(|| crate::queue::WhenDone {
            hang_up: self.hang_up,
            exit: self.exit,
            turn_off: self
                .turn_off_on
                .then(|| crate::queue::TurnOff::ALL[self.turn_off]),
            force: self.turn_off_on && self.force,
        })
    }

    /// Returns true when "Hide tab" is pressed.
    fn completion_page(&mut self, ui: &mut Ui, o: Pos2, item: &Item) -> bool {
        let p = ui.painter().clone();
        // The label as wide as its language makes it (half the row at most), then the path to
        // the row's end, shortened in the middle so the file's name stays in sight (#62).
        let (left, right) = (o.x + 33.0, o.x + 33.0 + 474.0);
        let label = winui::fit(
            ui,
            &p,
            left,
            o.y + 45.0,
            crate::i18n::t("Save To:"),
            winui::TEXT(),
            left + 237.0,
            "save-to-label",
        );
        // From the label's width: its rect is mirrored in a right-to-left interface.
        let at = (left + label.width() + 6.0).max(o.x + 90.0);
        crate::fileicons::paint_at(
            ui,
            &p,
            crate::fileicons::Kind::File(&item.file_name),
            egui::pos2(at, o.y + 33.0),
            16.0,
        );
        winui::fit_middle(
            ui,
            &p,
            at + crate::fileicons::INDENT,
            o.y + 45.0,
            &display_path(&item.dest),
            winui::TEXT(),
            right,
            "save-to-path",
        );
        winui::checkbox(
            ui,
            o + vec2(33.0, 55.0),
            &mut self.show_complete,
            "Show download complete dialog",
            true,
        );
        winui::etched_h(&p, o.x + 33.0, o.y + 74.0, 474.0);
        text(
            &p,
            o.x + 33.0,
            o.y + 89.0,
            crate::i18n::t(
                "These settings are unavailable when \"Show download complete dialog\" is turned on",
            ),
            winui::TEXT(),
        );
        // Used when the complete dialog is off (it asks what to do itself).
        let on = !self.show_complete;
        // Dial-up is hung up through Windows' rasdial; macOS and Linux have no such command.
        let hang_up = winui::checkbox(
            ui,
            o + vec2(33.0, 96.0),
            &mut self.hang_up,
            "Hang up modem when done",
            on && cfg!(windows),
        );
        winui::why_disabled(hang_up, on && !cfg!(windows), NO_DIAL_UP);
        winui::checkbox(
            ui,
            o + vec2(33.0, 114.0),
            &mut self.exit,
            "Exit Swoopdl when done",
            on,
        );
        winui::checkbox_until(
            ui,
            o + vec2(33.0, 132.0),
            &mut self.turn_off_on,
            "Turn off computer when done",
            on,
            Some(o.x + 267.0),
        );
        winui::checkbox(
            ui,
            o + vec2(52.0, 148.0),
            &mut self.force,
            "Force processes to terminate",
            on && self.turn_off_on,
        );
        if let Some(i) = winui::combo_light(
            ui,
            r(o, 267.0, 134.0, 119.0, 21.0),
            &crate::queue::TurnOff::LABELS,
            self.turn_off,
            on && self.turn_off_on,
            "progress-turn-off",
        ) {
            self.turn_off = i;
        }
        hide_tab(ui, o)
    }
}

/// "Hide tab" (401,135,96,21) with its 1 px #f9f9f9 focus ring.
fn hide_tab(ui: &mut Ui, o: Pos2) -> bool {
    // A longer translation ("Registerkarte ausblenden") widens it to the left, into the free
    // room right of the Remember caption (which ends before x 300).
    let rc = winui::button_rect_for(
        ui.painter(),
        r(o, 401.0, 135.0, 96.0, 21.0),
        "Hide tab",
        190.0,
    );
    winui::button(ui, rc, "Hide tab", ButtonKind::Normal, false, None).clicked()
}

fn is_recording(item: &Item) -> bool {
    item.video
        .as_ref()
        .is_some_and(|video| video.recording.is_some())
}

fn dismiss_control(item: &Item) -> (&'static str, Action) {
    if is_recording(item) {
        (crate::i18n::mark("Close"), Action::Close)
    } else {
        (crate::i18n::mark("Cancel"), Action::Cancel)
    }
}

/// Right end for text on the tab page (its frame is x 18..529).
pub(crate) fn pause_control(item: &Item, accent: bool) -> (&'static str, ButtonKind, Action) {
    if is_recording(item) && item.status == Status::Downloading {
        let finalizing = item
            .snap
            .as_ref()
            .is_some_and(|s| s.state == sdl_engine::download::State::Completing);
        return (
            crate::i18n::mark("Stop and save"),
            if finalizing {
                ButtonKind::Disabled
            } else if accent {
                ButtonKind::Accent
            } else {
                ButtonKind::Normal
            },
            if finalizing {
                Action::None
            } else {
                Action::Pause
            },
        );
    }
    match item.status {
        Status::Downloading => (
            // i18n: verb: pause the download
            crate::i18n::mark("Pause"),
            if accent {
                ButtonKind::Accent
            } else {
                ButtonKind::Normal
            },
            Action::Pause,
        ),
        Status::Stopped | Status::Error => (
            // i18n: verb: continue the download
            crate::i18n::mark("Resume"),
            ButtonKind::Normal,
            Action::Resume,
        ),
        _ => (
            crate::i18n::mark("Pause"),
            ButtonKind::Disabled,
            Action::None,
        ),
    }
}

fn downloaded_amount(item: &Item, frac: Option<f64>) -> String {
    if is_recording(item)
        && let Some(crate::model::Live {
            dl: crate::model::Job::Video { job, .. },
            ..
        }) = &item.live
    {
        let amount = size3(item.downloaded);
        if item
            .snap
            .as_ref()
            .is_some_and(|s| s.state == sdl_engine::download::State::Completing)
        {
            return format!("{} · {amount}", crate::i18n::t("Finalizing recording..."));
        }
        if let Some(elapsed) = job.recording_elapsed() {
            let secs = elapsed.as_secs();
            return format!(
                "{}:{:02}:{:02} · {amount}",
                secs / 3600,
                secs / 60 % 60,
                secs % 60
            );
        }
    }
    match frac {
        // No size: only how much has come, no 0 % that never moves.
        None => size3(item.downloaded),
        Some(frac) if crate::i18n::code() == "en" => {
            format!("{} ( {:.2} % )", size3(item.downloaded), frac * 100.0)
        }
        Some(frac) => format!(
            "{} ( {} )",
            size3(item.downloaded),
            crate::i18n::percent(frac, 2)
        ),
    }
}

// The rows sit 7 px inside the page's frame at the top and at the bottom (the Server row's
// descent included), with a slightly wider break after Status, as before.
fn status_page(
    ui: &Ui,
    o: Pos2,
    item: &Item,
    snap: Option<&Snapshot>,
    frac: Option<f64>,
    width: f32,
    extra_height: f32,
) {
    let p = &ui.painter().clone();
    let show_telemetry = crate::theme::layout().speed_panel != SpeedPanel::Off;
    if crate::dialogs::fluent_active() {
        p.rect_filled(
            r(o, 24.0, 30.0, width - 48.0, 140.0 + extra_height),
            crate::theme::metrics().dialog_panel_radius,
            crate::theme::colors()
                .component_color("dialogs.body", crate::theme::colors().egui_widget),
        );
    }
    // Long values are cut with "..." at the page edge and shown whole on hover.
    let fit = |key: &str, x: f32, base: f32, s: &str, color| {
        let (rect, cut) = winui::text_fit(p, o.x + x, o.y + base, s, color, o.x + width - 28.0);
        winui::copyable(ui, rect, key, s, cut);
    };
    let status = match item.status {
        Status::Downloading if is_recording(item) => {
            if snap.is_some_and(|s| s.state == sdl_engine::download::State::Completing) {
                crate::i18n::t("Finalizing recording...")
            } else if item.downloaded > 0 {
                crate::i18n::t("Recording live...")
            } else {
                crate::i18n::t("Connecting...")
            }
            .to_owned()
        }
        // A torrent reading and checking its files says so, not "Receiving data" (#39).
        _ if let Some(checking) = item.torrent_checking() => checking,
        // A torrent its debrid service is downloading (#44).
        Status::Downloading if item.at_service().is_some() => item.at_service().unwrap_or_default(),
        Status::Downloading => {
            // A video (yt-dlp) has no engine connections: data arriving is the sign.
            let receiving = snap.is_some_and(|s| {
                s.connections
                    .iter()
                    .any(|c| matches!(c.status, ConnStatus::Receiving))
            }) || ((item.video.is_some() || item.torrent.is_some())
                && item.rate() > 0.0);
            if receiving {
                crate::i18n::t("Receiving data...")
            } else {
                crate::i18n::t("Connecting...")
            }
            .to_owned()
        }
        // i18n: a download's status (state it is in, not a command): finished
        Status::Complete => crate::i18n::t("Complete").to_owned(),
        // i18n: a download's status (state it is in, not a command): stopped for now
        Status::Stopped => crate::i18n::t("Paused").to_owned(),
        // i18n: a download's status (state it is in, not a command): waiting in a queue
        Status::Queued => crate::i18n::t("Waiting").to_owned(),
        Status::Error => crate::i18n::fmt(
            // i18n: a download's status: it failed, with the reason
            crate::i18n::t("Error: {error}"),
            &[(
                "error",
                // i18n: the reason a download failed is not known
                item.error.as_deref().unwrap_or(crate::i18n::t("unknown")),
            )],
        ),
    };
    fit(
        "url",
        33.0,
        44.0,
        &crate::i18n::ltr(item.url.as_str()),
        winui::TEXT(),
    );
    let rows: [(&str, f32, f32, String); 6] = [
        // i18n: noun: label before the download's state
        (
            crate::i18n::mark("Status"),
            if show_telemetry { 67.0 } else { 61.0 },
            102.0,
            status,
        ),
        (
            crate::i18n::mark("File size"),
            if show_telemetry { 89.0 } else { 80.0 },
            135.0,
            item.size.map_or(String::new(), size3),
        ),
        (
            // i18n: label before the amount received so far
            crate::i18n::mark("Downloaded"),
            if show_telemetry { 111.0 } else { 96.0 },
            135.0,
            downloaded_amount(item, frac),
        ),
        (
            crate::i18n::mark("Transfer rate"),
            112.0,
            135.0,
            if item.status == Status::Downloading {
                model::rate(item.rate())
            } else {
                String::new()
            },
        ),
        (
            crate::i18n::mark("Time left"),
            128.0,
            135.0,
            item.time_left(),
        ),
        (
            // i18n: label: whether the server lets a stopped download continue (Yes / No)
            crate::i18n::mark("Resume capability"),
            if show_telemetry { 133.0 } else { 145.0 },
            135.0,
            match item.resumable {
                Some(true) => crate::i18n::t("Yes"),
                Some(false) => crate::i18n::t("No"),
                None => "",
            }
            .to_owned(),
        ),
    ];
    // A value starts 6 px after its label at the least (a long translation); the rows that share
    // the column at 135 (all but Status) keep sharing one.
    let after = |label: &str| 33.0 + winui::text_width(p, crate::i18n::t(label)).ceil() + 6.0;
    let rows = rows
        .into_iter()
        .filter(|row| !show_telemetry || !matches!(row.0, "Transfer rate" | "Time left"));
    let column = rows
        .clone()
        .filter(|r| r.2 == 135.0)
        .map(|r| after(r.0))
        .fold(135.0, f32::max);
    for (label, base, vx, value) in rows {
        let vx = if vx == 135.0 {
            column
        } else {
            vx.max(after(label))
        };
        text(
            p,
            o.x + 33.0,
            o.y + base,
            crate::i18n::t(label),
            winui::TEXT(),
        );
        // Light mode shows the status value in pure blue (light-dialogs.md).
        let vc = if label == "Status" {
            crate::theme::colors().status_value
        } else {
            winui::TEXT()
        };
        fit(label, vx, base, &value, vc);
    }
    // Where its server is (#140): a file download's (a torrent, a video or a gallery has no
    // single server of SDL's own). As the running download sees it, else as its last run did.
    if item.torrent.is_none()
        && item.video.is_none()
        && item.gallery.is_none()
        && item.zip_pick.is_none()
    {
        // i18n: label before where a download's server is (its country and round trip)
        let label = crate::i18n::t("Server");
        let base = o.y + if show_telemetry { 155.0 } else { 161.0 };
        text(p, o.x + 33.0, base, label, winui::TEXT());
        let seen = snap
            .and_then(|s| s.server.as_ref())
            .map(crate::whereis::Seen::from)
            .or_else(|| item.server.clone());
        crate::whereis::line(
            ui,
            o.x + column.max(33.0 + winui::text_width(p, label).ceil() + 6.0),
            base,
            o.x + width - 28.0,
            seen.as_ref(),
            &format!("progress-{}", item.id),
        );
    }
}

/// How much lower a torrent's details sit than a download's (and how much taller its window
/// is): its tab strip, where the connections caption is, would touch the buttons above.
fn torrent_drop(item: &Item) -> f32 {
    if item.torrent.is_some() { 6.0 } else { 0.0 }
}

impl Progress {
    /// A torrent's details: a tab strip where the connections caption is, the piece map in
    /// the segment bar, and the tab's table below.
    fn torrent_details(
        &mut self,
        ui: &mut Ui,
        p: &egui::Painter,
        o: Pos2,
        item: &Item,
        width: f32,
        extra_height: f32,
    ) {
        let shown = 6 + (extra_height / 17.0) as usize;
        let extra_width = width - 548.0;
        let d = match &item.live {
            Some(crate::model::Live {
                dl: crate::model::Job::Torrent(run),
                ..
            }) => Some(run.details()),
            // Finished and still shared (no Run): the session has it all the same, so the
            // tabs stay, the General tab's share ratio included.
            _ => self
                .host
                .as_ref()
                .and_then(|h| h.get())
                .zip(item.torrent.as_ref())
                .and_then(|(t, spec)| crate::torrents::details_of(&t, &spec.hash)),
        };
        let tabs = [
            // i18n: tab title: the torrent's files
            (TTab::Files, crate::i18n::mark("Files")),
            // i18n: tab title: the other computers sharing the torrent
            (TTab::Peers, crate::i18n::mark("Peers")),
            // i18n: tab title: the servers that list the peers
            (TTab::Trackers, crate::i18n::mark("Trackers")),
            // i18n: tab title: the parts the torrent is made of
            (TTab::Pieces, crate::i18n::mark("Pieces")),
            // i18n: tab title: general information
            (TTab::General, crate::i18n::mark("General")),
        ];
        // The usual tab control (the Scheduler's and Options' look): tabs sized to their
        // labels from the leading edge, the page under them holding the piece map and the
        // table.
        let english: Vec<&str> = tabs.iter().map(|t| t.1).collect();
        let light: Vec<winui::LightTab> = winui::tab_row(p, &english, 16.0, width - 18.0, 2.0, 8.0)
            .into_iter()
            .zip(tabs.iter())
            .map(|((x0, x1, _), (_, label))| winui::LightTab {
                label,
                sel: (x0 - 2.0, x1 + 2.0),
                unsel: (x0, x1),
            })
            .collect();
        let current = tabs.iter().position(|t| t.0 == self.ttab).unwrap_or(0);
        if let Some(i) = winui::tabs_light(
            ui,
            o,
            r(o, 14.0, 226.0, width - 27.0, 180.0 + extra_height),
            &light,
            current,
        ) {
            self.ttab = tabs[i].0;
        }
        let pieces = d.as_ref().map(|d| d.pieces.as_slice()).unwrap_or(&[]);
        piece_bar(p, o, pieces, width);
        let Some(d) = &d else {
            table_sized(
                ui,
                p,
                o,
                "t-none",
                &[(25.0, "")],
                &[],
                &[],
                false,
                None,
                shown,
                width,
            );
            text(
                p,
                o.x + 25.0,
                o.y + 312.0,
                crate::i18n::t("Shown while the torrent is downloading."),
                winui::TEXT(),
            );
            return;
        };
        match self.ttab {
            TTab::Files => {
                let rows: Vec<Vec<String>> = d
                    .files
                    .iter()
                    .map(|(_, f, on, done)| {
                        let pct = if !on {
                            // i18n: a torrent file the user chose not to download
                            crate::i18n::t("Skipped").to_owned()
                        } else if f.size == 0 {
                            crate::i18n::percent(1.0, 0)
                        } else {
                            crate::i18n::percent(*done as f64 / f.size as f64, 1)
                        };
                        vec![f.path.display().to_string(), model::size(f.size), pct]
                    })
                    .collect();
                let ticks: Vec<bool> = d.files.iter().map(|f| f.2).collect();
                let clicked =
                    files_table_at_width(ui, p, o, "t-files", &rows, &ticks, shown, width);
                // A box ticked or unticked (#39): the torrent downloads those files from now
                // on; the last one ticked can't be unticked (a torrent of nothing).
                if let Some(row) = clicked {
                    let mut on: Vec<bool> = ticks.clone();
                    on[row] = !on[row];
                    if on.iter().any(|b| *b) {
                        let chosen = d.files.iter().zip(&on).filter(|(_, b)| **b);
                        self.pending_choose = Some(Action::Choose {
                            files: chosen.clone().map(|(f, _)| f.0).collect(),
                            all: on.iter().all(|b| *b),
                            size: chosen.map(|(f, _)| f.1.size).sum(),
                        });
                    }
                }
            }
            TTab::Peers => {
                let rows: Vec<Vec<String>> = d
                    .peers
                    .iter()
                    .map(|q| {
                        vec![
                            q.addr.clone(),
                            if q.encrypted {
                                format!("MSE/PE {}", q.client.as_deref().unwrap_or(""))
                                    .trim_end()
                                    .to_owned()
                            } else {
                                q.client.clone().unwrap_or_default()
                            },
                            model::size(q.fetched),
                            model::size(q.uploaded),
                        ]
                    })
                    .chain(d.web_seeds.iter().map(|w| {
                        let status = if w.failed {
                            crate::i18n::t("Web seed (error)")
                        } else if w.busy {
                            crate::i18n::t("Web seed (active)")
                        } else {
                            crate::i18n::t("Web seed (idle)")
                        };
                        vec![
                            w.origin.clone(),
                            status.to_owned(),
                            model::size(w.fetched),
                            String::new(),
                        ]
                    }))
                    .collect();
                table_sized(
                    ui,
                    p,
                    o,
                    "t-peers",
                    &[
                        // i18n: column title: the web address (URL)
                        (25.0, crate::i18n::mark("Address")),
                        // i18n: column title: the peer's torrent program
                        (190.0, crate::i18n::mark("Client")),
                        // i18n: column title: how much came from the peer
                        (340.0 + extra_width, crate::i18n::mark("Received")),
                        // i18n: column title: how much went to the peer
                        (425.0 + extra_width, crate::i18n::mark("Sent")),
                    ],
                    &[185.0, 335.0 + extra_width, 420.0 + extra_width],
                    &rows,
                    false,
                    None,
                    shown,
                    width,
                );
            }
            TTab::Trackers => {
                let rows: Vec<Vec<String>> = if d.trackers.is_empty() {
                    vec![vec![
                        crate::i18n::t("None: peers come from the DHT and other peers").into(),
                    ]]
                } else {
                    d.trackers.iter().map(|t| vec![t.clone()]).collect()
                };
                // i18n: column title: a server that lists the peers
                let head = [(25.0, crate::i18n::mark("Tracker"))];
                table_sized(
                    ui,
                    p,
                    o,
                    "t-trackers",
                    &head,
                    &[],
                    &rows,
                    false,
                    None,
                    shown,
                    width,
                );
            }
            TTab::Pieces => {
                let have = pieces.iter().filter(|b| **b).count();
                let head = crate::i18n::fmt(
                    // i18n: {have} and {total} = numbers of pieces; {size} = one piece's size
                    crate::i18n::t("{have} of {total} pieces ({size} each)"),
                    &[
                        ("have", &crate::i18n::integer(have as u64)),
                        ("total", &crate::i18n::integer(pieces.len() as u64)),
                        ("size", &model::size(u64::from(d.piece_length))),
                    ],
                );
                table_sized(
                    ui,
                    p,
                    o,
                    "t-pieces",
                    &[(25.0, head.as_str())],
                    &[],
                    &[],
                    false,
                    None,
                    shown,
                    width,
                );
                piece_legend(p, o, width);
                piece_grid(p, o, pieces, width, extra_height);
            }
            TTab::General => {
                let st = d.stats.as_ref();
                let have = pieces.iter().filter(|b| **b).count();
                // What it sent in all its runs (#39; librqbit counts only this one), against what
                // it has: the same after a pause or a restart.
                let spec = item.torrent.as_ref();
                let sent = spec.map_or(0, |t| t.uploaded);
                let done = st.map_or(item.downloaded, |s| s.done);
                let ratio = crate::torrents::share_ratio_text(sent, done);
                let shared = spec.map_or(0, |t| t.seeded_secs);
                let hash = item
                    .torrent
                    .as_ref()
                    .map_or(String::new(), |t| t.hash.clone());
                let folder = item
                    .torrent
                    .as_ref()
                    .map_or(String::new(), |t| t.folder.display().to_string());
                let t = |s: &str| crate::i18n::t(s).to_owned();
                let rows = vec![
                    // i18n: the torrent's identifier
                    vec![t("Info hash"), hash],
                    vec![
                        t("Pieces"),
                        crate::i18n::fmt(
                            // i18n: {have} and {total} = numbers of pieces; {size} = one piece's size
                            crate::i18n::t("{have} of {total} ({size} each)"),
                            &[
                                ("have", &crate::i18n::integer(have as u64)),
                                ("total", &crate::i18n::integer(pieces.len() as u64)),
                                ("size", &model::size(u64::from(d.piece_length))),
                            ],
                        ),
                    ],
                    vec![
                        t("Peers"),
                        st.map_or(String::new(), |s| {
                            crate::i18n::fmt(
                                // i18n: {live} = peers connected now; {known} = peers heard of
                                crate::i18n::t("{live} connected, {known} known"),
                                &[
                                    ("live", &crate::i18n::integer(s.peers_live as u64)),
                                    ("known", &crate::i18n::integer(s.peers_seen as u64)),
                                ],
                            )
                        }),
                    ],
                    vec![
                        // i18n: how much was sent to other peers
                        t("Sent"),
                        model::size(sent),
                    ],
                    // i18n: sent divided by received
                    vec![t("Share ratio"), ratio],
                    vec![
                        // i18n: a torrent's General tab: how long it has been shared once finished, in all
                        t("Shared for"),
                        model::time(shared as f64),
                    ],
                    // i18n: label before the folder the torrent is saved in
                    vec![t("Saved in"), folder],
                    vec![
                        // i18n: noun: sharing the torrent with others after it is downloaded
                        t("Sharing"),
                        if let Some(policy) = spec.and_then(|s| s.share)
                            && item.status == crate::model::Status::Complete
                            && spec.is_some_and(|s| {
                                crate::torrents::sharing_limit_reached(s, done, policy.limits())
                                    .is_some()
                            })
                        {
                            t("Share limit reached")
                        } else if self.keep_sharing && spec.is_some_and(|s| s.share.is_some()) {
                            t("Uses this torrent's share limits")
                        } else if self.keep_sharing {
                            // i18n: a torrent's sharing, when Torrent settings keep it on
                            t("Goes on after the download finishes")
                        } else {
                            t("Stops when the download finishes")
                        },
                    ],
                ];
                table_sized(
                    ui,
                    p,
                    o,
                    "t-general",
                    &[
                        (25.0, crate::i18n::mark("Property")),
                        (130.0, crate::i18n::mark("Value")),
                    ],
                    &[125.0],
                    &rows,
                    false,
                    None,
                    shown,
                    width,
                );
            }
        }
    }
}

/// The segment bar as a piece map: a column is filled when the pieces under it are there.
fn piece_bar(p: &egui::Painter, o: Pos2, pieces: &[bool], width: f32) {
    let cols = (width - 37.0) as usize;
    let edge = width - 36.0;
    let (x0, y0) = (o.x + 17.0, o.y + 249.0);
    let border = crate::theme::colors().segment_border;
    fill(p, x0, y0, x0 + edge, y0, border);
    fill(p, x0, y0 + 14.0, x0 + edge, y0 + 14.0, border);
    fill(p, x0, y0, x0, y0 + 14.0, border);
    fill(p, x0 + edge, y0, x0 + edge, y0 + 14.0, border);
    let ix = o.x + 18.0;
    // Runs of equal columns, painted as one rectangle per row.
    let have = |c: usize| {
        if pieces.is_empty() {
            return false;
        }
        let a = c * pieces.len() / cols;
        let b = ((c + 1) * pieces.len() / cols).max(a + 1).min(pieces.len());
        pieces[a..b].iter().all(|x| *x)
    };
    let mut c = 0usize;
    while c < cols {
        let on = have(c);
        let mut e = c;
        while e + 1 < cols && have(e + 1) == on {
            e += 1;
        }
        for (row, cols) in seg_rows().enumerate() {
            let v = if on { cols.1 } else { cols.0 };
            let y = y0 + 1.0 + row as f32;
            fill(p, ix + c as f32, y, ix + e as f32, y, v);
        }
        c = e + 1;
    }
}

/// The Pieces tab's key, at the header's right: have / some / missing.
fn piece_legend(p: &egui::Painter, o: Pos2, width: f32) {
    let (done, partial, missing) = piece_colors();
    let mut x = o.x + width - 43.0;
    for (c, label) in [
        // i18n: legend: pieces not downloaded yet
        (missing, crate::i18n::mark("Missing")),
        // i18n: legend: pieces partly downloaded
        (partial, crate::i18n::mark("Some")),
        // i18n: legend: pieces downloaded
        (done, crate::i18n::mark("Have")),
    ] {
        let label = crate::i18n::t(label);
        x -= winui::text_width(p, label);
        text(p, x, o.y + 290.0, label, winui::TEXT());
        x -= 10.0;
        p.rect_filled(
            winui::rect(egui::Rect::from_min_size(
                egui::pos2(x, o.y + 282.0),
                egui::vec2(7.0, 7.0),
            )),
            1.0,
            c,
        );
        x -= 14.0;
    }
}

/// Pieces there, partly there (a square standing for several), missing.
fn piece_colors() -> (Color32, Color32, Color32) {
    let c = crate::theme::colors();
    (c.piece, c.piece_partial, c.piece_missing)
}

/// The Pieces tab: one square per piece (or per group of pieces when there are many).
fn piece_grid(p: &egui::Painter, o: Pos2, pieces: &[bool], width: f32, extra_height: f32) {
    if pieces.is_empty() {
        return;
    }
    let (left, top, w, h) = (o.x + 22.0, o.y + 302.0, width - 50.0, 94.0 + extra_height);
    let cols = (w / 7.0) as usize;
    let rows = (h / 7.0) as usize;
    let cells = (cols * rows).min(pieces.len());
    let (done, partial, missing) = piece_colors();
    for k in 0..cells {
        let a = k * pieces.len() / cells;
        let b = ((k + 1) * pieces.len() / cells)
            .max(a + 1)
            .min(pieces.len());
        let got = pieces[a..b].iter().filter(|x| **x).count();
        let c = if got == b - a {
            done
        } else if got > 0 {
            partial
        } else {
            missing
        };
        let (x, y) = (
            left + (k % cols) as f32 * 7.0,
            top + (k / cols) as f32 * 7.0,
        );
        p.rect_filled(
            winui::rect(egui::Rect::from_min_size(
                egui::pos2(x, y),
                egui::vec2(6.0, 6.0),
            )),
            1.0,
            c,
        );
    }
}

/// The Files tab's table of a torrent's files, ticked or not: the progress window's (`shown`: 6
/// rows) and the Files window's (torrentfiles.rs, taller). The row whose box was clicked.
pub(crate) fn files_table(
    ui: &mut Ui,
    p: &egui::Painter,
    o: Pos2,
    id: &str,
    rows: &[Vec<String>],
    checks: &[bool],
    shown: usize,
) -> Option<usize> {
    files_table_at_width(ui, p, o, id, rows, checks, shown, 548.0)
}

#[allow(clippy::too_many_arguments)]
fn files_table_at_width(
    ui: &mut Ui,
    p: &egui::Painter,
    o: Pos2,
    id: &str,
    rows: &[Vec<String>],
    checks: &[bool],
    shown: usize,
    width: f32,
) -> Option<usize> {
    let extra_width = width - 548.0;
    table_sized(
        ui,
        p,
        o,
        id,
        &[
            (25.0, crate::i18n::mark("File")),
            (335.0 + extra_width, crate::i18n::mark("Size")),
            (430.0 + extra_width, crate::i18n::mark("Done")),
        ],
        &[330.0 + extra_width, 425.0 + extra_width],
        rows,
        true,
        Some(checks),
        shown,
        width,
    )
}

/// The height of a [`table_sized`] of `shown` rows' body (the progress window's 6: 100 px).
pub(crate) fn table_body_height(shown: usize) -> f32 {
    17.0 * shown as f32 - 2.0
}

/// A table in the connections table's frame: headers at x, column lines at `seps`, rows of
/// text cut to their column (whole on hover), scrolled by the wheel. `checks`: a check box
/// before each row's icon, ticked or not (the Files tab); the row whose box was clicked.
#[allow(clippy::too_many_arguments)]
fn table_sized(
    ui: &mut Ui,
    p: &egui::Painter,
    o: Pos2,
    id: &str,
    heads: &[(f32, &str)],
    seps: &[f32],
    rows: &[Vec<String>],
    icons: bool,
    checks: Option<&[bool]>,
    shown: usize,
    width: f32,
) -> Option<usize> {
    let mut clicked = None;
    let body_h = table_body_height(shown);
    let outer = r(o, 17.0, 273.0, width - 35.0, body_h + 28.0);
    winui::solid(p, outer, winui::FIELD_EDGE());
    let (bg, head, line) = (
        winui::FIELD(),
        winui::LIST_HEADER(),
        crate::theme::colors().header_sep,
    );
    fill(
        p,
        o.x + 18.0,
        o.y + 274.0,
        o.x + width - 20.0,
        o.y + 299.0 + body_h,
        bg,
    );
    fill(
        p,
        o.x + 19.0,
        o.y + 275.0,
        o.x + width - 21.0,
        o.y + 298.0,
        head,
    );
    for x in seps {
        fill(p, o.x + x, o.y + 275.0, o.x + x, o.y + 298.0, line);
    }
    for (x, h) in heads {
        text(p, o.x + x, o.y + 290.0, crate::i18n::t(h), winui::TEXT());
    }
    let visible = shown;
    // Per window: each progress window scrolls its own tables.
    let key = egui::Id::unique(("torrent-table", id, ui.ctx().viewport_id()));
    let max_first = rows.len().saturating_sub(visible);
    let mut first = ui
        .ctx()
        .data(|d| d.get_temp::<usize>(key))
        .unwrap_or(0)
        .min(max_first);
    let body = r(o, 19.0, 299.0, width - 40.0, body_h);
    if ui.rect_contains_pointer(body) {
        let step = winui::wheel_steps(ui, key, body_h / visible as f32, visible as f32);
        first = first.saturating_add_signed(step).min(max_first);
        ui.ctx().data_mut(|d| d.insert_temp(key, first));
    }
    let clip = p.with_clip_rect(body);
    let right_of = |c: usize| seps.get(c).map_or(o.x + width - 28.0, |x| o.x + x - 4.0);
    for (k, row) in rows.iter().skip(first).take(visible + 1).enumerate() {
        let top = o.y + 299.0 + 17.0 * k as f32;
        for (c, cell) in row.iter().enumerate() {
            let mut x = heads.get(c).map_or(o.x + 25.0, |h| o.x + h.0);
            // A table of files (the Files tab): each name after its type's icon, and its
            // check box first when files can be chosen (#39). Only rows wholly shown take a
            // click (the one cut off under the frame doesn't).
            if icons
                && c == 0
                && let Some(&ticked) = checks.and_then(|t| t.get(first + k))
            {
                let mut on = ticked;
                let at = egui::pos2(x - 4.0, top + 2.0);
                if k < visible && winui::row_check(ui, &clip, at, &mut on, cell, (id, first + k)) {
                    clicked = Some(first + k);
                }
                x += 17.0;
            }
            if icons && c == 0 {
                crate::fileicons::paint_at(
                    ui,
                    &clip,
                    crate::fileicons::Kind::File(cell),
                    egui::pos2(x - 4.0, top),
                    16.0,
                );
                x += crate::fileicons::INDENT - 4.0;
            }
            let (rect, cut) =
                winui::text_fit(&clip, x, top + 12.0, cell, winui::TEXT(), right_of(c));
            // Cells hold info hashes, folders, trackers, peers: copyable (whole on hover).
            winui::copyable(ui, rect.intersect(body), (id, first + k, c), cell, cut);
        }
    }
    // The shared scroll bar (it was a thumb drawn alone, that couldn't be dragged).
    if rows.len() > visible {
        let mut pos = first as f32;
        if crate::scrollbar::bar(
            ui,
            key.with("bar"),
            r(o, width - 37.0, 275.0, 17.0, body_h + 24.0),
            true,
            rows.len() as f32,
            visible as f32,
            1.0,
            &mut pos,
        ) {
            let first = (pos.round().max(0.0) as usize).min(max_first);
            ui.ctx().data_mut(|d| d.insert_temp(key, first));
        }
    }
    clicked
}

/// The custom-drawn segment bar (spec "Segment bar"): 13-row gradients, red start columns.
fn segment_bar(p: &egui::Painter, o: Pos2, item: &Item, snap: Option<&Snapshot>, width: f32) {
    let edge = width - 36.0;
    let (x0, y0) = (o.x + 17.0, o.y + 249.0);
    let border = crate::theme::colors().segment_border;
    fill(p, x0, y0, x0 + edge, y0, border);
    fill(p, x0, y0 + 14.0, x0 + edge, y0 + 14.0, border);
    fill(p, x0, y0, x0, y0 + 14.0, border);
    fill(p, x0 + edge, y0, x0 + edge, y0 + 14.0, border);
    for (x, y) in [
        (x0, y0),
        (x0 + edge, y0),
        (x0, y0 + 14.0),
        (x0 + edge, y0 + 14.0),
    ] {
        px(p, x, y, crate::theme::colors().segment_corner);
    }
    // Paint a run of columns [a, b] with one of the three row profiles.
    let run = |a: f32, b: f32, which: usize| {
        if b < a {
            return;
        }
        for (row, cols) in seg_rows().enumerate() {
            let c = match which {
                0 => cols.0,
                1 => cols.1,
                _ => cols.2,
            };
            fill(p, a, y0 + 1.0 + row as f32, b, y0 + 1.0 + row as f32, c);
        }
    };
    let ix = o.x + 18.0;
    run(ix, ix + (edge - 2.0), 0);
    let Some(total) = item.size.filter(|t| *t > 0) else {
        return;
    };
    let col = |v: u64| (v as f64 / total as f64 * f64::from(edge - 1.0)).floor() as f32;
    let segments: Vec<(u64, u64)> = match snap {
        Some(s) if !s.segments.is_empty() => s
            .segments
            .iter()
            .map(|g| (g.start, g.cursor - g.start))
            .collect(),
        _ => vec![(0, item.downloaded)],
    };
    for (start, done) in segments {
        let sx = ix + col(start);
        let n = col(done);
        if n > 1.0 {
            run(sx + 1.0, (sx + n - 1.0).min(ix + (edge - 2.0)), 1);
        }
        run(sx, sx, 2);
    }
}

/// Transfer details for the Fluent, Mac and Win themes.
fn connection_details(
    ui: &mut Ui,
    p: &egui::Painter,
    o: Pos2,
    item: &Item,
    snap: Option<&Snapshot>,
    width: f32,
    extra_height: f32,
) {
    let c = crate::theme::colors();
    let radius = crate::theme::metrics().connections_radius;
    let panel = r(o, 17.0, 247.0, width - 35.0, 174.0 + extra_height);
    p.rect_filled(
        panel,
        radius,
        c.component_color("connections.panel", c.egui_widget),
    );
    p.rect_stroke(
        panel,
        radius,
        egui::Stroke::new(1.0, c.component_color("connections.border", c.list_frame)),
        egui::StrokeKind::Inside,
    );
    let aggregate = item.video.is_some() || item.gallery.is_some() || item.zip_pick.is_some();
    let label = if aggregate {
        crate::i18n::t("Download telemetry")
    } else {
        crate::i18n::t("Start positions and download progress by connections")
    };
    let (rect, cut) = winui::text_fit(
        p,
        o.x + 29.0,
        o.y + 263.0,
        label,
        winui::TEXT(),
        o.x + width - 30.0,
    );
    if cut {
        winui::full_on_hover(ui, rect, "connection-map-title", label);
    }
    if aggregate {
        // Video and gallery tooling has no SDL-engine per-connection snapshots.
        let (kind, backend) = if item.video.is_some() {
            ("Video download", "yt-dlp")
        } else {
            ("Gallery download", "gallery-dl")
        };
        winui::text_font(
            p,
            egui::FontId::proportional(13.0),
            o.x + 34.0,
            o.y + 296.0,
            crate::i18n::t(kind),
            winui::TEXT(),
        );
        winui::text_font(
            p,
            egui::FontId::proportional(13.0),
            o.x + 34.0,
            o.y + 322.0,
            crate::i18n::t("Managed by"),
            c.muted,
        );
        winui::text_font(
            p,
            egui::FontId::proportional(13.0),
            o.x + 139.0,
            o.y + 322.0,
            backend,
            c.accent,
        );
        winui::text_font(
            p,
            egui::FontId::proportional(12.0),
            o.x + 34.0,
            o.y + 367.0,
            crate::i18n::t("Individual connection statistics are unavailable for this download."),
            c.muted,
        );
    } else {
        draw_connection_map(
            p,
            r(o, 29.0, 270.0, width - 59.0, 14.0),
            radius.min(5.0),
            item,
            snap,
        );
        connections(ui, p, o + egui::vec2(0.0, 20.0), snap, width, extra_height);
    }
}

fn draw_connection_map(
    p: &egui::Painter,
    track: egui::Rect,
    radius: f32,
    item: &Item,
    snap: Option<&Snapshot>,
) {
    let c = crate::theme::colors();
    p.rect_filled(track, radius, c.meter_track);
    let inner = track.shrink(2.0);
    if let Some(total) = item.size.filter(|&size| size > 0) {
        let x = |byte: u64| {
            inner.left() + (byte.min(total) as f64 / total as f64) as f32 * inner.width()
        };
        let fill_range = |start, end| {
            if end > start {
                let rect = egui::Rect::from_min_max(
                    egui::pos2(x(start), inner.top()),
                    egui::pos2(x(end), inner.bottom()),
                );
                p.rect_filled(rect, radius.min(2.0), c.accent);
            }
        };
        if let Some(snap) = snap.filter(|snap| !snap.segments.is_empty()) {
            for segment in &snap.segments {
                fill_range(segment.start, segment.cursor);
            }
            for segment in &snap.segments {
                let start = x(segment.start);
                p.line_segment(
                    [
                        egui::pos2(start, inner.top()),
                        egui::pos2(start, inner.bottom()),
                    ],
                    egui::Stroke::new(1.0, winui::TEXT()),
                );
            }
        } else {
            fill_range(0, item.downloaded);
        }
    }
    p.rect_stroke(
        track,
        radius,
        egui::Stroke::new(1.0, c.list_frame),
        egui::StrokeKind::Inside,
    );
}

/// The connections table (spec "Connections table"): N. · Downloaded · Info.
fn connections(
    ui: &mut Ui,
    p: &egui::Painter,
    o: Pos2,
    snap: Option<&Snapshot>,
    width: f32,
    extra_height: f32,
) {
    let outer = r(o, 17.0, 273.0, width - 35.0, 128.0 + extra_height);
    if themed_connections() {
        // The surrounding telemetry card supplies the border. No raised inset frame.
        p.rect_filled(
            outer.shrink2(egui::vec2(1.0, 0.0)),
            4.0,
            crate::theme::colors().egui_panel,
        );
    } else {
        winui::solid(p, outer, winui::FIELD_EDGE());
        fill(
            p,
            o.x + 18.0,
            o.y + 274.0,
            o.x + width - 20.0,
            o.y + 399.0 + extra_height,
            // Every list's background (IDM's light one is mauve, #beb4be).
            winui::FIELD(),
        );
    }
    fill(
        p,
        o.x + 19.0,
        o.y + 275.0,
        o.x + width - 38.0,
        o.y + 298.0,
        winui::LIST_HEADER(),
    );
    for x in [61.0, 163.0] {
        fill(
            p,
            o.x + x,
            o.y + 275.0,
            o.x + x,
            o.y + 298.0,
            crate::theme::colors().header_sep,
        );
    }
    // Column titles end in "..." before their column's line, whole on hover; a long "N." starts
    // at the list's edge.
    let head = |x: f32, right: f32, label: &str| {
        let (rc, cut) = winui::text_fit(p, o.x + x, o.y + 290.0, label, winui::TEXT(), o.x + right);
        if cut {
            winui::full_on_hover(ui, rc, ("connections-head", x as i32), label);
        }
    };
    // i18n: column title: connection number (abbreviation of Number)
    let number = crate::i18n::t("N.");
    head(26.0, 57.0, number);
    // i18n: column title: bytes this connection received
    head(69.0, 159.0, crate::i18n::t("Downloaded"));
    // i18n: column title: what the connection is doing
    head(172.0, width - 41.0, crate::i18n::t("Info"));
    // Listed by connection number, like IDM (the engine reports them in arrival order).
    let mut conns: Vec<_> = snap
        .map(|s| s.connections.iter().collect())
        .unwrap_or_default();
    conns.sort_by_key(|c| c.id);
    if conns.is_empty() && themed_connections() {
        winui::text_font(
            p,
            egui::FontId::proportional(12.0),
            o.x + 33.0,
            o.y + 338.0,
            crate::i18n::t("Waiting for connection information"),
            crate::theme::colors().muted,
        );
    }
    let key = egui::Id::unique(("conn-scroll", ui.ctx().viewport_id()));
    let visible = 6 + (extra_height / 17.0) as usize;
    let max_first = conns.len().saturating_sub(visible);
    let mut first = ui
        .ctx()
        .data(|d| d.get_temp::<usize>(key))
        .unwrap_or(0)
        .min(max_first);
    let body = r(o, 19.0, 298.0, width - 56.0, 17.0 * visible as f32);
    if ui.rect_contains_pointer(body) {
        let step = winui::wheel_steps(ui, key, 17.0, visible as f32);
        first = first.saturating_add_signed(step).min(max_first);
        ui.ctx().data_mut(|d| d.insert_temp(key, first));
    }
    let clip = p.with_clip_rect(body);
    let c = crate::theme::colors();
    let stripe = crate::theme::layout()
        .connection_stripes
        .then(|| c.component_color("connections.stripe", c.egui_widget));
    for (k, c) in conns.iter().skip(first).take(visible).enumerate() {
        let top = body.top() + 17.0 * k as f32;
        if (first + k) % 2 == 1
            && let Some(color) = stripe
        {
            winui::solid(
                &clip,
                egui::Rect::from_min_size(
                    egui::pos2(body.left(), top),
                    egui::vec2(body.width(), 17.0),
                ),
                color,
            );
        }
        winui::text_right_within(
            &clip,
            o.x + 51.0,
            top + 12.0,
            &(u64::from(c.id) + 1).to_string(),
            winui::TEXT(),
            o.x + 22.0,
        );
        text(
            &clip,
            o.x + 69.0,
            top + 12.0,
            &size3(c.downloaded),
            winui::TEXT(),
        );
        let info = match &c.status {
            ConnStatus::Connecting => crate::i18n::t("Connecting...").to_owned(),
            ConnStatus::Receiving => crate::i18n::t("Receiving data...").to_owned(),
            ConnStatus::Retrying(e) => crate::i18n::fmt(
                // i18n: a connection's state: it failed and tries again, with the reason
                crate::i18n::t("Retrying: {error}"),
                &[("error", &crate::errors::describe(e))],
            ),
            ConnStatus::Finished => String::new(),
            ConnStatus::Failed(e) => crate::i18n::fmt(
                crate::i18n::t("Error: {error}"),
                &[("error", &crate::errors::describe(e))],
            ),
            ConnStatus::Retired { host, cap } => crate::i18n::fmt(
                // i18n: a connection closed because the server allows only that many
                &crate::i18n::tn(
                    u64::from(*cap),
                    "{host} allows {n} connection",
                    "{host} allows {n} connections",
                ),
                &[("host", &crate::i18n::ltr(host))],
            ),
        };
        // The Info column ends at the scrollbar.
        let (rect, cut) = winui::text_fit(
            &clip,
            o.x + 172.0,
            top + 12.0,
            &info,
            winui::TEXT(),
            o.x + width - 41.0,
        );
        if cut {
            winui::full_on_hover(ui, rect.intersect(body), ("conn", c.id), &info);
        }
    }
    // The shared scroll bar (a track and thumb were drawn here, the thumb not draggable).
    if conns.len() > visible {
        let mut pos = first as f32;
        if crate::scrollbar::bar(
            ui,
            key.with("bar"),
            r(o, width - 37.0, 275.0, 17.0, 124.0 + extra_height),
            true,
            conns.len() as f32,
            visible as f32,
            1.0,
            &mut pos,
        ) {
            let first = (pos.round().max(0.0) as usize).min(max_first);
            ui.ctx().data_mut(|d| d.insert_temp(key, first));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_canvas_uses_extra_space_and_keeps_controls_accessible_when_small() {
        let minimum = [FULL_WIDTH, 610.0];
        assert_eq!(
            progress_canvas(minimum, vec2(900.0, 760.0)),
            ([900.0, 760.0], 150.0)
        );
        assert_eq!(
            progress_canvas(minimum, vec2(800.0, 450.0)),
            ([800.0 - crate::scrollbar::THICK, 610.0], 0.0)
        );
        assert_eq!(progress_canvas(minimum, vec2(400.0, 450.0)), (minimum, 0.0));
    }

    /// A download of unknown size has no percentage in its title (from #384).
    #[test]
    fn the_title_has_a_percentage_only_with_a_size() {
        assert!(!window_title(None, "clip.mp4").contains('%'));
        assert!(window_title(Some(0.445), "clip.mp4").starts_with("44% "));
    }

    #[test]
    fn progress_starts_compact_and_explicit_tabs_open_full_view() {
        let mut p = Progress::new(1, true);
        assert!(p.compact);

        p.show_tab("limit");
        assert!(!p.compact);
        assert_eq!(p.tab, Tab::Limiter);

        p.show_tab("compact");
        assert!(p.compact);

        p.show_tab("peers");
        assert!(!p.compact);
        assert!(p.details);
        assert!(p.ttab == TTab::Peers);
    }

    #[test]
    fn hide_tab_takes_the_tab_off_the_strip() {
        let mut p = Progress::new(1, true);
        p.tab = Tab::Limiter;
        p.hide(Tab::Limiter);
        assert_eq!(p.tab, Tab::Status, "back on Download status");
        assert_eq!(p.hidden_tabs, [Tab::Limiter], "Speed Limiter off the strip");
        p.hide(Tab::Limiter);
        p.hide(Tab::Status);
        assert_eq!(
            p.hidden_tabs,
            [Tab::Limiter],
            "once each, never Download status"
        );
        p.hide(Tab::Completion);
        assert_eq!(p.hidden_tabs, [Tab::Limiter, Tab::Completion]);
        p.show_tab("limit");
        assert_eq!(p.tab, Tab::Limiter, "asked for, it comes back");
        assert_eq!(p.hidden_tabs, [Tab::Completion], "the other stays hidden");
    }

    #[test]
    fn show_hidden_tabs_brings_them_all_back() {
        let mut p = Progress::new(1, true);
        p.hide(Tab::Limiter);
        p.hide(Tab::Completion);
        p.show_hidden_tabs();
        assert!(p.hidden_tabs.is_empty(), "every tab back on the strip");
        assert_eq!(p.tab, Tab::Status, "the page shown stays as it was");
    }
}
