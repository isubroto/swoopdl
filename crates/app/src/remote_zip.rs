//! Remote ZIP preview window and background jobs.

mod batch;
pub use batch::{Pick, Run};
use std::collections::BTreeSet;
use std::path::PathBuf;

use sdl_extract::remote_zip::{self, Archive, Entry};
use tokio::runtime::Handle;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::app::RequestParts;
use crate::dialogs::Outcome;
use crate::i18n::t;

enum Finished {
    Listed(Result<(Archive, Vec<Entry>), String>),
    Saved(Archive, Result<bool, String>),
    Folder(Option<PathBuf>, bool),
}

pub struct Preview {
    rt: Handle,
    cancel: CancellationToken,
    job: Option<oneshot::Receiver<Finished>>,
    archive: Option<Archive>,
    entries: Vec<Entry>,
    selected: BTreeSet<usize>,
    error: Option<String>,
    saved: bool,
}

impl Preview {
    pub fn new(rt: &Handle, ctx: &egui::Context, url: Url, parts: RequestParts) -> Self {
        let cancel = CancellationToken::new();
        let (tx, rx) = oneshot::channel();
        let (worker_rt, worker_cancel, repaint) = (rt.clone(), cancel.clone(), ctx.clone());
        rt.spawn_blocking(move || {
            let result = remote_zip::list(worker_rt, url, parts.headers, parts.opts, worker_cancel);
            let _ = tx.send(Finished::Listed(result));
            repaint.request_repaint();
        });
        Self {
            rt: rt.clone(),
            cancel,
            job: Some(rx),
            archive: None,
            entries: Vec::new(),
            selected: BTreeSet::new(),
            error: None,
            saved: false,
        }
    }

    fn start_save(&mut self, ctx: &egui::Context, folder: PathBuf) {
        let (Some(selected), Some(mut archive)) =
            (self.selected.first().copied(), self.archive.take())
        else {
            return;
        };
        let entry = &self.entries[selected];
        let index = entry.index;
        let basename = entry.name.rsplit(['/', '\\']).next().unwrap_or_default();
        let name = sdl_engine::naming::sanitize(basename);
        let name = if name.is_empty() {
            "entry".to_owned()
        } else {
            name
        };
        let (tx, rx) = oneshot::channel();
        let (cancel, repaint) = (self.cancel.clone(), ctx.clone());
        self.job = Some(rx);
        self.error = None;
        self.saved = false;
        self.rt.spawn_blocking(move || {
            let dest = rfd::FileDialog::new()
                .set_directory(folder)
                .set_file_name(name)
                .save_file();
            let result = dest.map_or(Ok(false), |path| {
                remote_zip::save(&mut archive, index, &path, &cancel).map(|()| true)
            });
            let _ = tx.send(Finished::Saved(archive, result));
            repaint.request_repaint();
        });
    }

    pub fn show(&mut self, ctx: &egui::Context, folder: PathBuf) -> Outcome<(PathBuf, Pick, bool)> {
        if let Some(job) = &mut self.job {
            match job.try_recv() {
                Ok(finished) => {
                    self.job = None;
                    match finished {
                        Finished::Folder(Some(folder), later) => {
                            match Pick::new(self.selected.iter().map(|&row| &self.entries[row])) {
                                Ok(pick) => return Outcome::Done((folder, pick, later)),
                                Err(error) => self.error = Some(error),
                            }
                        }
                        Finished::Folder(None, _) => {}
                        Finished::Listed(Ok((archive, entries))) => {
                            self.archive = Some(archive);
                            self.entries = entries;
                        }
                        Finished::Listed(Err(error)) => self.error = Some(t(&error).to_owned()),
                        Finished::Saved(archive, result) => {
                            self.archive = Some(archive);
                            match result {
                                Ok(saved) => self.saved = saved,
                                Err(error) => self.error = Some(t(&error).to_owned()),
                            }
                        }
                    }
                }
                Err(oneshot::error::TryRecvError::Closed) => {
                    self.job = None;
                    self.error = Some(t("The ZIP preview stopped unexpectedly.").to_owned());
                }
                Err(oneshot::error::TryRecvError::Empty) => {}
            }
        }
        let busy = self.job.is_some();
        let mut save_clicked = false;
        let mut later = false;
        let outcome = crate::dialogs::question(
            ctx,
            "remote-zip",
            "Remote ZIP preview",
            [560.0, 400.0],
            false,
            crate::winui::BG(),
            |ui, origin| {
                ui.scope_builder(
                    egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(
                        origin + egui::vec2(12.0, 12.0),
                        egui::vec2(536.0, 376.0),
                    )),
                    |ui| {
                        ui.horizontal(|ui| {
                            save_clicked = ui
                                .add_enabled(
                                    !busy && self.archive.is_some() && !self.selected.is_empty(),
                                    egui::Button::new(t(if self.selected.len() > 1 {
                                        "Download to folder..."
                                    } else {
                                        "Save selected file..."
                                    })),
                                )
                                .clicked();
                            if !busy && !self.entries.is_empty() {
                                if self.selected.len() > 1 {
                                    later = ui.button(t("Download Later")).clicked();
                                }
                                if ui.button(t("Select all")).clicked() {
                                    self.selected = self
                                        .entries
                                        .iter()
                                        .enumerate()
                                        .filter_map(|(i, e)| e.downloadable.then_some(i))
                                        .collect();
                                }
                                if ui.button(t("Clear")).clicked() {
                                    self.selected.clear();
                                }
                                ui.label(self.selected.len().to_string());
                            }
                            if busy {
                                ui.spinner();
                                ui.label(t(if self.entries.is_empty() {
                                    "Reading ZIP directory..."
                                } else {
                                    "Saving ZIP entry..."
                                }));
                            } else if self.saved {
                                ui.label(t("File saved."));
                            }
                        });
                        if let Some(error) = &self.error {
                            ui.colored_label(crate::theme::colors().error, error);
                        }
                        if self.archive.is_some() && self.entries.is_empty() {
                            ui.label(t("The ZIP is empty."));
                        }
                        egui::ScrollArea::vertical()
                            .max_height((ui.available_height() - 32.0).max(0.0))
                            .auto_shrink([false, false])
                            .show_rows(ui, 22.0, self.entries.len(), |ui, rows| {
                                for row in rows {
                                    let entry = &self.entries[row];
                                    ui.horizontal(|ui| {
                                        let label = egui::Button::selectable(
                                            self.selected.contains(&row),
                                            &entry.name,
                                        )
                                        .truncate();
                                        let response = ui
                                            .add_enabled_ui(!busy && entry.downloadable, |ui| {
                                                ui.add_sized([408.0, 22.0], label)
                                            })
                                            .inner;
                                        if response.clicked() {
                                            if !self.selected.insert(row) {
                                                self.selected.remove(&row);
                                            }
                                            self.saved = false;
                                            self.error = None;
                                        }
                                        if entry.downloadable {
                                            response.on_hover_text(&entry.name);
                                        } else {
                                            response.on_disabled_hover_text(t(
                                                "This ZIP entry cannot be saved.",
                                            ));
                                        }
                                        ui.label(crate::dialogs::dialog_size(entry.size));
                                    });
                                }
                            });
                        let close = ui
                            .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.button(t("Close")).clicked()
                            });
                        if close.inner || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                            Outcome::Closed
                        } else {
                            Outcome::Open
                        }
                    },
                )
                .inner
            },
        );
        if (save_clicked || later) && self.selected.len() > 1 && matches!(outcome, Outcome::Open) {
            let (tx, rx) = oneshot::channel();
            let repaint = ctx.clone();
            self.job = Some(rx);
            self.rt.spawn_blocking(move || {
                let folder = rfd::FileDialog::new().set_directory(folder).pick_folder();
                let _ = tx.send(Finished::Folder(folder, later));
                repaint.request_repaint();
            });
        } else if save_clicked && matches!(outcome, Outcome::Open) {
            self.start_save(ctx, folder);
        }
        outcome
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
