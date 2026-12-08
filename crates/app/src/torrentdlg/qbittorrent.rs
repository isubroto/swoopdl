use super::{read_source, spinner};
use crate::dialogs::{Outcome, window};
use crate::i18n::{mark, t};
use crate::torrents::Remote;
use crate::winui::{self, ButtonKind, r, text};
use egui::pos2;
use sdl_torrent::{Source, qbittorrent};
use tokio::sync::oneshot;

pub(super) struct Handoff {
    source: String,
    remote: Option<Remote>,
    address: String,
    username: String,
    password: String,
    start: bool,
    task: Option<oneshot::Receiver<Result<(), String>>>,
    error: Option<String>,
    sent: bool,
}

impl Handoff {
    pub(super) fn new(source: String, remote: Option<Remote>) -> Self {
        Self {
            source,
            remote,
            address: "http://127.0.0.1:8080".into(),
            username: "admin".into(),
            password: String::new(),
            start: false,
            task: None,
            error: None,
            sent: false,
        }
    }

    pub(super) fn show(&mut self, ctx: &egui::Context, rt: &tokio::runtime::Handle) -> Outcome<()> {
        if let Some(task) = &mut self.task {
            match task.try_recv() {
                Err(oneshot::error::TryRecvError::Empty) => {}
                result => {
                    self.task = None;
                    match result {
                        Ok(Ok(())) => self.sent = true,
                        Ok(Err(error)) => self.error = Some(error),
                        Err(_) => {
                            self.error =
                                Some(t("Could not send the torrent to qBittorrent.").into())
                        }
                    }
                }
            }
        }
        let outcome = window(
            ctx,
            "qbittorrent-handoff",
            mark("Send to qBittorrent"),
            [530.0, 240.0],
            false,
            winui::BG(),
            |ui, o| {
                let p = ui.painter().clone();
                let busy = self.task.is_some();
                if self.sent {
                    winui::paragraph(
                        &p,
                        o.x + 18.0,
                        o.y + 35.0,
                        t("Torrent sent. Follow its progress in qBittorrent."),
                        winui::TEXT(),
                        o.x + 512.0,
                        18.0,
                    );
                } else {
                    winui::paragraph(
                        &p,
                        o.x + 18.0,
                        o.y + 27.0,
                        t("Use a running qBittorrent Web UI. Its default save folder applies."),
                        winui::TEXT(),
                        o.x + 512.0,
                        16.0,
                    );
                    let labels = [t("Web UI address"), t("Username"), t("Password")];
                    let left = winui::label_column(&p, 18.0, &labels, 145.0).min(265.0);
                    for (index, ((label, value), password)) in labels
                        .into_iter()
                        .zip([&mut self.address, &mut self.username, &mut self.password])
                        .zip([false, false, true])
                        .enumerate()
                    {
                        let y = 54.0 + index as f32 * 30.0;
                        text(&p, o.x + 18.0, o.y + y + 15.0, label, winui::TEXT());
                        winui::edit(
                            ui,
                            r(o, left, y, 512.0 - left, 22.0),
                            value,
                            !busy,
                            password,
                        );
                    }
                    winui::checkbox(
                        ui,
                        pos2(o.x + 18.0, o.y + 150.0),
                        &mut self.start,
                        mark("Start downloading immediately"),
                        !busy,
                    );
                    if busy {
                        spinner(ui, pos2(o.x + 25.0, o.y + 185.0), 6.0);
                        text(
                            &p,
                            o.x + 40.0,
                            o.y + 190.0,
                            t("Sending torrent…"),
                            winui::TEXT(),
                        );
                    } else if let Some(error) = &self.error {
                        let (rect, cut) = winui::text_fit(
                            &p,
                            o.x + 18.0,
                            o.y + 190.0,
                            error,
                            winui::ERROR(),
                            o.x + 512.0,
                        );
                        if cut {
                            winui::full_on_hover(ui, rect, "qbittorrent-error", error);
                        }
                    }
                }
                let primary = if self.sent {
                    mark("Close")
                } else {
                    mark("Send")
                };
                let buttons = winui::buttons_to_right(
                    &p,
                    512.0,
                    8.0,
                    &[(mark("Back"), 78.0), (primary, 86.0)],
                    18.0,
                );
                if !self.sent
                    && winui::button(
                        ui,
                        r(o, buttons[0].0, 205.0, buttons[0].1, 24.0),
                        "Back",
                        if busy {
                            ButtonKind::Disabled
                        } else {
                            ButtonKind::Normal
                        },
                        false,
                        None,
                    )
                    .clicked()
                {
                    return Outcome::Closed;
                }
                let ready = !busy
                    && (self.sent
                        || (!self.username.trim().is_empty()
                            && !self.password.is_empty()
                            && !self.address.trim().is_empty()));
                if winui::button(
                    ui,
                    r(o, buttons[1].0, 205.0, buttons[1].1, 24.0),
                    primary,
                    if ready {
                        ButtonKind::Default
                    } else {
                        ButtonKind::Disabled
                    },
                    false,
                    None,
                )
                .clicked()
                    && ready
                {
                    if self.sent {
                        return Outcome::Done(());
                    }
                    self.send(rt, ctx);
                }
                Outcome::Open
            },
        );
        if self.task.is_some() {
            Outcome::Open
        } else if self.sent && matches!(outcome, Outcome::Closed) {
            Outcome::Done(())
        } else {
            outcome
        }
    }

    fn send(&mut self, rt: &tokio::runtime::Handle, ctx: &egui::Context) {
        self.error = None;
        let address = match qbittorrent::endpoint(&self.address) {
            Ok(address) => address,
            Err(error) => {
                self.error = Some(error.to_string());
                return;
            }
        };
        let (username, password) = (
            self.username.trim().to_owned(),
            std::mem::take(&mut self.password),
        );
        let magnet = Source::magnet(&self.source);
        let path = self.source.trim_matches('"').to_owned();
        let web = self.remote.clone();
        let start = self.start;
        let ctx = ctx.clone();
        let not_found = t("Enter a magnet link or choose a .torrent file").to_owned();
        let (sender, receiver) = oneshot::channel();
        self.task = Some(receiver);
        rt.spawn(async move {
            let result = async {
                let source = read_source(magnet, web, path, not_found).await?;
                qbittorrent::send(address.as_str(), username, password, source, start)
                    .await
                    .map_err(|error| error.to_string())
            }
            .await;
            let _ = sender.send(result);
            ctx.request_repaint();
        });
    }
}
