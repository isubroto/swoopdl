use crate::{dialogs::Outcome, i18n::t};
use tokio::{runtime::Handle, sync::oneshot, task::AbortHandle};

type Listing = Result<Vec<sdl_music::Track>, String>;

pub struct Music {
    link: String,
    rows: Vec<(bool, sdl_music::Track)>,
    job: Option<(AbortHandle, oneshot::Receiver<Listing>)>,
    audio: Option<(AbortHandle, oneshot::Receiver<Result<String, String>>)>,
    skip: bool,
    playlist: bool,
    status: String,
}

impl Drop for Music {
    fn drop(&mut self) {
        if let Some((job, _)) = self.audio.take() {
            job.abort();
        }
        if let Some((job, _)) = self.job.take() {
            job.abort();
        }
    }
}

impl Music {
    pub fn new(link: String) -> Self {
        Self {
            link,
            rows: Vec::new(),
            job: None,
            audio: None,
            skip: false,
            playlist: false,
            status: String::new(),
        }
    }

    fn convert_local(&mut self, ctx: &egui::Context, rt: &Handle) {
        let tracks: Vec<_> = self
            .rows
            .iter()
            .filter(|(on, row)| *on && !(self.skip && row.explicit))
            .map(|(_, song)| song.clone())
            .collect();
        let Some(tool) = sdl_tools::tools_dir().and_then(|dir| sdl_tools::ffmpeg::installed(&dir))
        else {
            self.status = t("Install FFmpeg first").into();
            return;
        };
        let source = if tracks.len() == 1 {
            rfd::FileDialog::new().pick_file()
        } else {
            rfd::FileDialog::new()
                .set_title(t("Select folder with audio named by Spotify track ID"))
                .pick_folder()
        };
        let Some(source) = source else {
            return;
        };
        let Some(directory) = rfd::FileDialog::new()
            .set_title(t("Select output folder"))
            .pick_folder()
        else {
            return;
        };
        let job = sdl_tools::music::Job {
            source: sdl_tools::music::Source::Local(source),
            directory,
            opts: Default::default(),
            metadata_only: false,
            cover: None,
            lyrics: None,
        };
        let (tx, rx) = oneshot::channel();
        let repaint = ctx.clone();
        self.status.clear();
        let task = rt.spawn(async move {
            let result = job
                .run(tool, tracks)
                .await
                .map(|rows| {
                    let failed = rows.iter().filter(|r| r.error.is_some()).count();
                    let skipped = rows.iter().filter(|r| r.skipped).count();
                    let error = rows
                        .iter()
                        .find_map(|r| r.error.as_deref())
                        .unwrap_or_default();
                    format!(
                        "{} {} · {} {} · {} {} {}",
                        rows.len() - failed - skipped,
                        t("Saved"),
                        skipped,
                        t("Skipped"),
                        failed,
                        t("Failed"),
                        error
                    )
                })
                .map_err(|e| e.to_string());
            let _ = tx.send(result);
            repaint.request_repaint();
        });
        self.audio = Some((task.abort_handle(), rx));
    }

    pub fn show(&mut self, ctx: &egui::Context, rt: &Handle) -> bool {
        if let Some((_, rx)) = &mut self.job {
            match rx.try_recv() {
                Ok(Ok(rows)) => {
                    self.job = None;
                    if rows.is_empty() {
                        self.status = t("No tracks found").into();
                    } else if sdl_music::spotify::public_collection(&self.link) {
                        self.status = t("Public Spotify lists may be incomplete. Set SDL_SPOTIFY_TOKEN for API access.").into();
                    }
                    self.rows = rows.into_iter().map(|row| (true, row)).collect();
                }
                Ok(Err(error)) => {
                    self.job = None;
                    self.status = error;
                }
                Err(oneshot::error::TryRecvError::Empty) => {}
                Err(oneshot::error::TryRecvError::Closed) => {
                    self.job = None;
                    self.status = t("Cancelled").into();
                }
            }
        }
        if let Some((_, rx)) = &mut self.audio {
            match rx.try_recv() {
                Ok(result) => {
                    self.status = result.unwrap_or_else(|e| e);
                    self.audio = None;
                }
                Err(oneshot::error::TryRecvError::Empty) => {}
                Err(oneshot::error::TryRecvError::Closed) => {
                    self.status = t("Cancelled").into();
                    self.audio = None;
                }
            }
        }
        let mut convert = false;
        let mut save = false;
        let outcome: Outcome<()> = crate::dialogs::question(
            ctx,
            "spotify-catalog",
            "Spotify",
            [560.0, 420.0],
            false,
            crate::winui::BG(),
            |ui, origin| {
                ui.scope_builder(
                    egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(
                        origin + egui::vec2(12.0, 12.0),
                        egui::vec2(536.0, 396.0),
                    )),
                    |ui| {
                        ui.label(t("Export metadata or convert local audio to MP3."));
                        ui.label(&self.link);
                        ui.horizontal(|ui| {
                            if let Some((job, _)) = &self.audio {
                                ui.spinner();
                                if ui.button(t("Cancel")).clicked() {
                                    job.abort();
                                    self.audio = None;
                                    self.status = t("Cancelled").into();
                                }
                            } else if let Some((job, _)) = &self.job {
                                ui.spinner();
                                if ui.button(t("Cancel")).clicked() {
                                    job.abort();
                                    self.job = None;
                                    self.status = t("Cancelled").into();
                                }
                            } else if ui.button(t("Load tracks")).clicked() {
                                let (tx, rx) = oneshot::channel();
                                let link = self.link.clone();
                                let repaint = ctx.clone();
                                self.status.clear();
                                let task = rt.spawn(async move {
                                    let result = sdl_music::catalog::load(&link, false)
                                        .await
                                        .map_err(|e| e.to_string());
                                    let _ = tx.send(result);
                                    repaint.request_repaint();
                                });
                                self.job = Some((task.abort_handle(), rx));
                            }
                            ui.checkbox(&mut self.skip, t("Skip explicit tracks"));
                            ui.checkbox(&mut self.playlist, "M3U8");
                        });
                        ui.horizontal(|ui| {
                            for (label, value) in
                                [(t("Select all"), true), (t("Select none"), false)]
                            {
                                if ui.button(label).clicked() {
                                    for (selected, _) in &mut self.rows {
                                        *selected = value;
                                    }
                                }
                            }
                            let enabled = self.job.is_none()
                                && self.audio.is_none()
                                && self
                                    .rows
                                    .iter()
                                    .any(|(on, row)| *on && !(self.skip && row.explicit));
                            save = ui
                                .add_enabled(
                                    enabled,
                                    egui::Button::new(t("Save selected tracks...")),
                                )
                                .clicked();
                            convert = ui
                                .add_enabled(enabled, egui::Button::new(t("Local MP3...")))
                                .clicked();
                        });
                        ui.label(&self.status);
                        let height = ui.spacing().interact_size.y;
                        egui::ScrollArea::vertical().max_height(245.0).show_rows(
                            ui,
                            height,
                            self.rows.len(),
                            |ui, range| {
                                for (on, row) in &mut self.rows[range] {
                                    ui.add_enabled_ui(!(self.skip && row.explicit), |ui| {
                                        ui.horizontal(|ui| {
                                            ui.checkbox(on, "");
                                            ui.add(
                                                egui::Label::new(format!(
                                                    "{} — {}",
                                                    row.artists.join(", "),
                                                    row.name
                                                ))
                                                .truncate(),
                                            );
                                        });
                                    });
                                }
                            },
                        );
                        Outcome::Open
                    },
                )
                .inner
            },
        );
        if convert {
            self.convert_local(ctx, rt);
        }
        if save {
            let name = if self.playlist {
                "spotify.m3u8"
            } else {
                "spotify.json"
            };
            if let Some(path) = rfd::FileDialog::new().set_file_name(name).save_file() {
                let tracks: Vec<_> = self
                    .rows
                    .iter()
                    .filter(|(on, row)| *on && !(self.skip && row.explicit))
                    .map(|(_, row)| row.clone())
                    .collect();
                let save = if path.is_file() {
                    sdl_music::pipeline::replace_export
                } else {
                    sdl_music::save
                };
                self.status = match save(&path, &tracks) {
                    Ok(()) => t("Saved").into(),
                    Err(e) => e.to_string(),
                };
            }
        }
        matches!(outcome, Outcome::Closed)
    }
}
