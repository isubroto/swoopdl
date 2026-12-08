use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use egui::{Pos2, Ui};
use sdl_engine::{Ed2kOptions, Ed2kSession, Ed2kStatus};
use sdl_tools::kelpie;

use crate::dialogs::{Outcome, question};
use crate::i18n::{mark, t};
use crate::winui::{self, ButtonKind, LIGHT_BG, LIGHT_TEXT, r};

pub(super) struct Edit {
    options: Ed2kOptions,
    port: String,
    upload: String,
    ratio: String,
    minutes: String,
    status: String,
    job: Option<Receiver<Result<String, String>>>,
}

impl Edit {
    pub(super) fn new(options: Ed2kOptions) -> Self {
        Self {
            port: options.port.to_string(),
            upload: options.upload_kib.to_string(),
            ratio: options.seed_ratio_percent.to_string(),
            minutes: options.seed_minutes.to_string(),
            options,
            status: String::new(),
            job: None,
        }
    }

    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        rt: &tokio::runtime::Handle,
        session: Option<&Ed2kSession>,
    ) -> Outcome<Ed2kOptions> {
        if let Some(job) = &self.job {
            match job.try_recv() {
                Ok(result) => {
                    self.status = result.unwrap_or_else(|error| error);
                    self.job = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.status = t("Kelpie setup stopped").into();
                    self.job = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        let defaults = kelpie::with_managed(Ed2kOptions::default());
        let executable = defaults
            .executable
            .or_else(|| std::env::var_os("SWOOPDL_KELPIE").map(PathBuf::from));
        let server_list = defaults
            .server_list
            .or_else(|| std::env::var_os("SWOOPDL_ED2K_SERVER_LIST").map(PathBuf::from));
        let network = session.map(|session| {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
            network_lines(session.status())
        });
        question(
            ctx,
            "opt-ed2k",
            "eD2k settings",
            [618.0, 548.0],
            false,
            LIGHT_BG(),
            |ui, o| {
                let painter = ui.painter().clone();
                path_row(
                    ui,
                    o,
                    14.0,
                    mark("Kelpie executable"),
                    "ed2k-helper",
                    &mut self.options.executable,
                    executable.as_deref(),
                );
                path_row(
                    ui,
                    o,
                    70.0,
                    mark("eD2k server list (server.met)"),
                    "ed2k-servers",
                    &mut self.options.server_list,
                    server_list.as_deref(),
                );
                path_row(
                    ui,
                    o,
                    126.0,
                    mark("Kad bootstrap list (nodes.dat)"),
                    "ed2k-nodes",
                    &mut self.options.node_list,
                    defaults.node_list.as_deref(),
                );
                winui::checkbox_light(
                    ui,
                    o + egui::vec2(16.0, 189.0),
                    &mut self.options.enable_kad,
                    "Enable Kad",
                    true,
                );
                winui::checkbox_light(
                    ui,
                    o + egui::vec2(266.0, 189.0),
                    &mut self.options.enable_upnp,
                    "Map ports on the router",
                    true,
                );
                winui::text(
                    &painter,
                    o.x + 16.0,
                    o.y + 230.0,
                    t("Listen port (0 = automatic)"),
                    LIGHT_TEXT(),
                );
                winui::text(
                    &painter,
                    o.x + 266.0,
                    o.y + 230.0,
                    t("Upload limit (KiB/s, 0 = unlimited)"),
                    LIGHT_TEXT(),
                );
                winui::spin_box(
                    ui,
                    r(o, 16.0, 238.0, 125.0, 25.0),
                    &mut self.port,
                    0,
                    u16::MAX.into(),
                    true,
                    "ed2k-port",
                );
                winui::spin_box(
                    ui,
                    r(o, 266.0, 238.0, 125.0, 25.0),
                    &mut self.upload,
                    0,
                    u32::MAX.into(),
                    true,
                    "ed2k-upload",
                );
                winui::checkbox_light(
                    ui,
                    o + egui::vec2(16.0, 281.0),
                    &mut self.options.seed_after_download,
                    "Seed after download",
                    true,
                );
                winui::checkbox_light(
                    ui,
                    o + egui::vec2(266.0, 281.0),
                    &mut self.options.refresh_lists,
                    "Refresh stale lists on startup",
                    true,
                );
                let auto = self.options.seed_after_download;
                winui::text(
                    &painter,
                    o.x + 16.0,
                    o.y + 321.0,
                    t("Seed ratio (%, 0 = unlimited)"),
                    LIGHT_TEXT(),
                );
                winui::text(
                    &painter,
                    o.x + 266.0,
                    o.y + 321.0,
                    t("Seed time (minutes, 0 = unlimited)"),
                    LIGHT_TEXT(),
                );
                winui::spin_box(
                    ui,
                    r(o, 16.0, 329.0, 125.0, 25.0),
                    &mut self.ratio,
                    0,
                    u16::MAX.into(),
                    auto,
                    "ed2k-seed-ratio",
                );
                winui::spin_box(
                    ui,
                    r(o, 266.0, 329.0, 125.0, 25.0),
                    &mut self.minutes,
                    0,
                    u32::MAX.into(),
                    auto,
                    "ed2k-seed-minutes",
                );

                let kind = if self.job.is_some() {
                    ButtonKind::Disabled
                } else {
                    ButtonKind::Normal
                };
                for (x, label, action) in [
                    (16.0, mark("Install Kelpie"), Setup::Install),
                    (156.0, mark("Refresh server list"), Setup::Servers),
                    (296.0, mark("Refresh Kad list"), Setup::Nodes),
                ] {
                    if winui::button_light(ui, r(o, x, 367.0, 132.0, 27.0), label, kind, false)
                        .clicked()
                    {
                        self.start_setup(ui.ctx(), rt, action);
                    }
                }
                if let Some(lines) = &network {
                    for (index, line) in lines.iter().enumerate() {
                        let (rect, clipped) = winui::label_into(
                            &painter,
                            o.x + 16.0,
                            o.y + 417.0 + index as f32 * 22.0,
                            line,
                            LIGHT_TEXT(),
                            o.x + 602.0,
                            o.x + 16.0,
                        );
                        winui::readable(ui, rect, ("ed2k-network-line", index), line);
                        if clipped {
                            winui::full_on_hover(ui, rect, ("ed2k-network", index), line);
                        }
                    }
                }
                let (rect, clipped) = winui::label_into(
                    &painter,
                    o.x + 16.0,
                    o.y + 497.0,
                    &self.status,
                    LIGHT_TEXT(),
                    o.x + 602.0,
                    o.x + 16.0,
                );
                if clipped {
                    winui::full_on_hover(ui, rect, "ed2k-status", &self.status);
                }
                if winui::escape_pressed(ui)
                    || winui::button_light(
                        ui,
                        r(o, 520.0, 510.0, 82.0, 25.0),
                        "Cancel",
                        ButtonKind::Normal,
                        false,
                    )
                    .clicked()
                {
                    return Outcome::Closed;
                }
                if winui::button_light(
                    ui,
                    r(o, 428.0, 510.0, 82.0, 25.0),
                    "OK",
                    ButtonKind::Default,
                    false,
                )
                .clicked()
                {
                    let (Ok(port), Ok(upload), Ok(ratio), Ok(minutes)) = (
                        self.port.parse(),
                        self.upload.parse(),
                        self.ratio.parse(),
                        self.minutes.parse(),
                    ) else {
                        self.status = t("Enter a valid eD2k port and limits").into();
                        return Outcome::Open;
                    };
                    self.options.port = port;
                    self.options.upload_kib = upload;
                    self.options.seed_ratio_percent = ratio;
                    self.options.seed_minutes = minutes;
                    match self.options.validate_paths() {
                        Ok(()) => return Outcome::Done(self.options.clone()),
                        Err(error) => self.status = crate::errors::describe(&error),
                    }
                }
                Outcome::Open
            },
        )
    }

    fn start_setup(&mut self, ctx: &egui::Context, rt: &tokio::runtime::Handle, action: Setup) {
        let Some(dir) = sdl_tools::tools_dir() else {
            self.status = t("Could not find the tools folder").into();
            return;
        };
        let net = crate::settings::own_net();
        let (send, recv) = mpsc::channel();
        self.job = Some(recv);
        self.status = t("Downloading…").into();
        let ctx = ctx.clone();
        rt.spawn(async move {
            let result = match action {
                Setup::Install => kelpie::install(&dir, &net)
                    .await
                    .map(|_| t("Kelpie installed").into()),
                Setup::Servers => kelpie::refresh_list(&dir, &net, false)
                    .await
                    .map(|_| t("Server list refreshed").into()),
                Setup::Nodes => kelpie::refresh_list(&dir, &net, true)
                    .await
                    .map(|_| t("Kad list refreshed").into()),
            };
            let _ = send.send(result.map_err(|e| e.to_string()));
            ctx.request_repaint();
        });
    }
}

enum Setup {
    Install,
    Servers,
    Nodes,
}

fn network_lines(status: Ed2kStatus) -> Vec<String> {
    use crate::i18n::{fmt, integer};

    match status {
        Ed2kStatus::Offline => vec![t("Kelpie is idle").into()],
        Ed2kStatus::Starting => vec![t("Connecting to the eD2k network…").into()],
        Ed2kStatus::Failed(error) => vec![error],
        Ed2kStatus::Online {
            active,
            kad_enabled,
            network,
        } => {
            let Some(network) = network else {
                return vec![t("Waiting for Kelpie network status…").into()];
            };
            let server = match (network.is_server_connected, network.is_high_id) {
                (true, true) => t("Server connected (High ID)"),
                (true, false) => t("Server connected (Low ID)"),
                (false, _) => t("No eD2k server connected"),
            };
            let kad = if kad_enabled {
                let label = if network.is_kad_firewalled {
                    t("Kad: {nodes} nodes (firewalled)")
                } else {
                    t("Kad: {nodes} nodes")
                };
                fmt(label, &[("nodes", &integer(network.kad_nodes.into()))])
            } else {
                t("Kad is off").into()
            };
            let mut lines = vec![
                fmt(
                    t("{server} · Active transfers: {active}"),
                    &[("server", server), ("active", &integer(active as u64))],
                ),
                kad,
            ];
            if network.is_behind_carrier_nat {
                lines.push(t("Carrier-grade NAT detected").into());
            }
            let proxy = match network.proxy_issue.as_str() {
                "" => None,
                "unreachable" => Some(t("SOCKS5 proxy is unreachable")),
                "noUdp" => Some(t("SOCKS5 proxy does not relay UDP")),
                _ => Some(t("SOCKS5 proxy connection issue")),
            };
            lines.extend(proxy.map(str::to_owned));
            lines
        }
    }
}

fn path_row(
    ui: &mut Ui,
    o: Pos2,
    y: f32,
    label: &'static str,
    id: &'static str,
    value: &mut Option<PathBuf>,
    fallback: Option<&Path>,
) {
    if let Some(path) = winui::picked(ui.ctx(), id) {
        *value = Some(path);
    }
    let painter = ui.painter().clone();
    winui::text(&painter, o.x + 16.0, o.y + y + 14.0, t(label), LIGHT_TEXT());
    let path = value.as_deref().or(fallback);
    let path = path.map_or_else(
        || t("No file selected").into(),
        |path| path.display().to_string(),
    );
    let (rect, clipped) = winui::label_into(
        &painter,
        o.x + 16.0,
        o.y + y + 37.0,
        &path,
        LIGHT_TEXT(),
        o.x + 410.0,
        o.x + 16.0,
    );
    if clipped {
        winui::full_on_hover(ui, rect, id, &path);
    }
    if winui::button_light(
        ui,
        r(o, 420.0, y + 16.0, 86.0, 25.0),
        "Browse…",
        ButtonKind::Normal,
        false,
    )
    .clicked()
    {
        let title = t(label).to_owned();
        winui::start_pick(ui.ctx(), id, move || {
            rfd::FileDialog::new().set_title(title).pick_file()
        });
    }
    let kind = if value.is_some() {
        ButtonKind::Normal
    } else {
        ButtonKind::Disabled
    };
    if winui::button_light(
        ui,
        r(o, 516.0, y + 16.0, 86.0, 25.0),
        "Use default",
        kind,
        false,
    )
    .clicked()
    {
        *value = None;
    }
}
