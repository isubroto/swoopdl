use crate::{dialogs::Outcome, i18n::t};
use tokio::{runtime::Handle, sync::oneshot, task::AbortHandle};

type Listing = Result<Vec<sdl_music::Track>, String>;

pub struct Music {
    link: String,
    rows: Vec<(bool, sdl_music::Track)>,
    job: Option<(AbortHandle, oneshot::Receiver<Listing>)>,
    audio: Option<(AbortHandle, oneshot::Receiver<Result<String, String>>)>,
    options: sdl_music::Options,
    providers: String,
    updates: Option<tokio::sync::mpsc::UnboundedReceiver<(usize, Option<String>)>>,
    errors: Vec<Option<String>>,
    completed: usize,
    total: usize,
    exporting: bool,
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
            options: Default::default(),
            providers: sdl_music::Options::default().audio_providers.join(", "),
            updates: None,
            errors: Vec::new(),
            completed: 0,
            total: 0,
            exporting: false,
            skip: false,
            playlist: false,
            status: String::new(),
        }
    }

    fn start(&mut self, ctx: &egui::Context, rt: &Handle, local: bool, export: bool) {
        use sdl_tools::music::{Job, Provider, Source};
        let (indices, tracks): (Vec<_>, Vec<_>) = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, (on, row))| *on && !(self.skip && row.explicit))
            .map(|(i, (_, song))| (i, song.clone()))
            .unzip();
        let providers: Vec<String> = self
            .providers
            .split(',')
            .map(|p| p.trim().to_owned())
            .collect();
        if !local
            && !export
            && providers
                .iter()
                .any(|p| !sdl_music::providers::NAMES.contains(&p.as_str()))
        {
            self.status = format!(
                "{}: {}",
                t("Providers"),
                sdl_music::providers::NAMES.join(", ")
            );
            return;
        }
        let opts = if local {
            Default::default()
        } else {
            sdl_music::Options {
                format: self.options.format.clone(),
                bitrate: self.options.bitrate.clone(),
                output: self.options.output.clone(),
                ..Default::default()
            }
        };
        let name = if self.playlist {
            "spotify.m3u8"
        } else {
            "spotify.json"
        };
        let (tx, rx) = oneshot::channel();
        let (update, updates) = tokio::sync::mpsc::unbounded_channel();
        self.exporting = export;
        self.total = if export { 0 } else { tracks.len() };
        self.completed = 0;
        self.errors = vec![None; self.rows.len()];
        self.updates = Some(updates);
        self.status.clear();
        let repaint = ctx.clone();
        let task = rt.spawn(async move {
            let result: Result<String, String> = async {
                let cancelled = || t("Cancelled").to_string();
                if export {
                    let path = rfd::AsyncFileDialog::new()
                        .set_file_name(name)
                        .save_file()
                        .await
                        .ok_or_else(cancelled)?
                        .path()
                        .to_owned();
                    return tokio::task::spawn_blocking(move || {
                        let save = if path.is_file() {
                            sdl_music::pipeline::replace_export
                        } else {
                            sdl_music::save
                        };
                        save(&path, &tracks)
                            .map(|()| t("Saved").to_string())
                            .map_err(|e| e.to_string())
                    })
                    .await
                    .map_err(|e| e.to_string())?;
                }
                let tool = sdl_tools::tools_dir()
                    .and_then(|dir| sdl_tools::ffmpeg::installed(&dir))
                    .ok_or_else(|| t("Install FFmpeg first").to_string())?;
                let source = if local {
                    let dialog = rfd::AsyncFileDialog::new();
                    let file = if tracks.len() == 1 {
                        dialog.pick_file().await
                    } else {
                        dialog
                            .set_title(t("Select folder with audio named by Spotify track ID"))
                            .pick_folder()
                            .await
                    };
                    Source::Local(file.ok_or_else(cancelled)?.path().to_owned())
                } else {
                    Source::Provider(Provider {
                        audio: providers,
                        search_query: None,
                        only_verified_results: false,
                        options: Default::default(),
                        ffmpeg_args: String::new(),
                    })
                };
                let directory = rfd::AsyncFileDialog::new()
                    .set_title(t("Select output folder"))
                    .pick_folder()
                    .await
                    .ok_or_else(cancelled)?
                    .path()
                    .to_owned();
                let job = Job {
                    source,
                    directory,
                    opts,
                    metadata_only: false,
                    cover: None,
                    lyrics: None,
                };
                let rows = job
                    .run_with_progress(tool, tracks, Default::default(), |i, row| {
                        let _ = update.send((indices[i], row.error.clone()));
                        repaint.request_repaint();
                    })
                    .await
                    .map_err(|e| e.to_string())?;
                let failed = rows.iter().filter(|r| r.error.is_some()).count();
                let skipped = rows.iter().filter(|r| r.skipped).count();
                Ok(format!(
                    "{} {} / {} {} / {} {}",
                    rows.len() - failed - skipped,
                    t("Saved"),
                    skipped,
                    t("Skipped"),
                    failed,
                    t("Failed")
                ))
            }
            .await;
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
                    self.errors.clear();
                    self.total = 0;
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
        if let Some(rx) = &mut self.updates {
            while let Ok((index, error)) = rx.try_recv() {
                self.completed += 1;
                self.errors[index] = error;
            }
        }
        let mut download = false;
        let mut convert = false;
        let mut save = false;
        let outcome: Outcome<()> = crate::dialogs::question(
            ctx,
            "spotify-catalog",
            "Spotify",
            [620.0, 500.0],
            false,
            crate::winui::BG(),
            |ui, origin| {
                ui.scope_builder(
                    egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(
                        origin + egui::vec2(12.0, 12.0),
                        egui::vec2(596.0, 476.0),
                    )),
                    |ui| {
                        ui.add(egui::Label::new(&self.link).truncate())
                            .on_hover_text(&self.link);
                        ui.horizontal(|ui| {
                            if let Some((job, _)) = &self.audio {
                                ui.spinner();
                                if !self.exporting && ui.button(t("Cancel")).clicked() {
                                    job.abort();
                                    self.audio = None;
                                    self.updates = None;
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
                            download = ui
                                .add_enabled(enabled, egui::Button::new(t("Download")))
                                .clicked();
                            convert = ui
                                .add_enabled(enabled, egui::Button::new(t("Local MP3...")))
                                .clicked();
                        });
                        ui.add_enabled_ui(self.audio.is_none(), |ui| {
                            ui.horizontal(|ui| {
                                for (label, current, choices) in [
                                    (
                                        t("Format"),
                                        &mut self.options.format,
                                        sdl_music::controls::FORMATS,
                                    ),
                                    (
                                        t("Bitrate"),
                                        &mut self.options.bitrate,
                                        sdl_music::controls::RATES,
                                    ),
                                ] {
                                    ui.label(label);
                                    egui::ComboBox::from_id_salt(label)
                                        .width(75.0)
                                        .selected_text(current.as_str())
                                        .show_ui(ui, |ui| {
                                            for &value in choices {
                                                ui.selectable_value(current, value.into(), value);
                                            }
                                        });
                                }
                                ui.label(t("Providers"))
                                    .on_hover_text(sdl_music::providers::NAMES.join(", "));
                                ui.text_edit_singleline(&mut self.providers);
                            });
                            ui.horizontal(|ui| {
                                ui.label(t("Output template"));
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.options.output)
                                        .desired_width(390.0),
                                );
                            });
                        });
                        if self.total > 0 {
                            ui.add(
                                egui::ProgressBar::new(self.completed as f32 / self.total as f32)
                                    .text(format!("{} / {}", self.completed, self.total)),
                            );
                        }
                        ui.add(egui::Label::new(&self.status).truncate())
                            .on_hover_text(&self.status);
                        let height = ui.spacing().interact_size.y;
                        egui::ScrollArea::vertical().max_height(245.0).show_rows(
                            ui,
                            height,
                            self.rows.len(),
                            |ui, range| {
                                for index in range {
                                    let (on, row) = &mut self.rows[index];
                                    ui.add_enabled_ui(!(self.skip && row.explicit), |ui| {
                                        ui.horizontal(|ui| {
                                            ui.checkbox(on, "");
                                            if let Some(Some(error)) = self.errors.get(index) {
                                                ui.colored_label(
                                                    ui.visuals().error_fg_color,
                                                    t("Failed"),
                                                )
                                                .on_hover_text(error);
                                            }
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
        if convert || download || save {
            self.start(ctx, rt, convert, save);
        }
        matches!(outcome, Outcome::Closed)
    }
}
