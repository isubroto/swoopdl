// SPDX-License-Identifier: GPL-3.0-or-later
// Swoopdl, modified 2026-12-29. Adapted from minimode.rs and traypanel.rs
// https://github.com/anefzaoui/misterdownloadmanager/tree/06d7ec44/crates/app/src
use super::{App, active_download};
use crate::{
    i18n::{fmt, percent, t},
    model::{self, Item, Status},
    progress,
};
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct Mini {
    followed: HashSet<u64>,
    cancelling: HashSet<u64>,
}

pub(super) enum Command {
    Pause(u64),
    Resume(u64),
    Cancel(u64),
}

impl Mini {
    pub(super) fn rows<'a>(&mut self, items: &'a [Item]) -> Vec<&'a Item> {
        // Keep paused rows in list order so Resume stays under the pointer.
        let mut next = HashSet::new();
        let mut cancelling = HashSet::new();
        let rows = items
            .iter()
            .filter(|i| {
                if self.cancelling.contains(&i.id) && i.live.is_some() {
                    cancelling.insert(i.id);
                    return false;
                }
                let keep = active_download(i)
                    || (self.followed.contains(&i.id)
                        && matches!(i.status, Status::Stopped | Status::Error));
                if keep {
                    next.insert(i.id);
                }
                keep
            })
            .collect();
        self.followed = next;
        self.cancelling = cancelling;
        rows
    }
}

fn details(item: &Item) -> String {
    let done = model::size3(item.downloaded);
    let mut parts = Vec::new();
    if let Some(f) = item.fraction() {
        parts.push(percent(f, 0));
    }
    parts.push(match item.size.filter(|s| *s > 0) {
        Some(size) => fmt(
            t("{done} of {size}"),
            &[("done", &done), ("size", &model::size3(size))],
        ),
        None => done,
    });
    if item.live.is_some() {
        parts.push(model::rate(item.rate()));
        let left = item.time_left();
        if !left.is_empty() {
            parts.push(left);
        }
    } else {
        parts.push(item.status_text());
    }
    parts.join(" · ")
}

fn row(ui: &mut egui::Ui, item: &Item) -> Option<Command> {
    let mut command = None;
    ui.push_id(item.id, |ui| {
        ui.add(egui::Label::new(&item.file_name).truncate())
            .on_hover_text(&item.file_name);
        ui.horizontal(|ui| {
            let (label, _, action) = progress::pause_control(item, false);
            if ui
                .add_enabled(
                    !matches!(action, progress::Action::None),
                    egui::Button::new(t(label)),
                )
                .clicked()
            {
                command = Some(match action {
                    progress::Action::Pause => Command::Pause(item.id),
                    progress::Action::Resume => Command::Resume(item.id),
                    _ => return,
                });
            }
            if ui.button(t("Cancel")).clicked() {
                command = Some(Command::Cancel(item.id));
            }
            ui.add(egui::ProgressBar::new(
                item.fraction().unwrap_or_default() as f32
            ));
        });
        let line = details(item);
        ui.add(egui::Label::new(&line).truncate())
            .on_hover_text(item.error.as_ref().unwrap_or(&line));
    });
    command
}

const MIN: [f32; 2] = [330., 165.];

impl App {
    pub(super) fn mini_action(&mut self, command: Command) {
        let Some(mini) = &mut self.mini else { return };
        match command {
            Command::Pause(id) => {
                mini.followed.insert(id);
                self.stop_by_hand(id);
            }
            Command::Resume(id) => {
                mini.followed.insert(id);
                self.start(id, false);
            }
            Command::Cancel(id) => {
                mini.followed.remove(&id);
                mini.cancelling.insert(id);
                self.stop_by_hand(id);
                self.progress.retain(|p| p.id != id);
            }
        }
    }

    pub(super) fn show_mini(&mut self, ctx: &egui::Context) {
        let Some(mini) = &mut self.mini else { return };
        let rows = mini.rows(&self.items);
        let mut top = self.settings.mini_on_top;
        let mut size = self.settings.mini_size;
        let mut show = false;
        let mut close = false;
        let mut action = None;
        let builder = crate::quiet(egui::ViewportBuilder::default())
            .with_title(format!("Swoopdl · {}", t("Mini mode")))
            .with_icon(crate::app_icon())
            .with_min_inner_size(MIN)
            .with_inner_size([
                (size[0] as f32).clamp(MIN[0], 1920.),
                (size[1] as f32).clamp(MIN[1], 1080.),
            ])
            .with_resizable(true)
            .with_window_level(if top {
                egui::WindowLevel::AlwaysOnTop
            } else {
                egui::WindowLevel::Normal
            });
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("sdl-mini"),
            builder,
            |ui, _| {
                close = crate::dialogs::close_requested(ui);
                ui.ctx().input(|i| {
                    let v = i.viewport();
                    if v.maximized != Some(true)
                        && v.minimized != Some(true)
                        && let Some(rect) = v.inner_rect
                        && rect.is_positive()
                    {
                        size = [rect.width().round() as u32, rect.height().round() as u32];
                    }
                });
                egui::CentralPanel::default().show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        show = ui.button(t("Show main window")).clicked();
                        ui.checkbox(&mut top, t("Stay on top"));
                    });
                    ui.separator();
                    if rows.is_empty() {
                        ui.label(t("No active downloads"));
                    }
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for item in &rows {
                            if let Some(cmd) = row(ui, item) {
                                action = Some(cmd);
                            }
                            ui.separator();
                        }
                    });
                });
            },
        );
        if size != self.settings.mini_size || top != self.settings.mini_on_top {
            self.settings.mini_size = size;
            self.settings.mini_on_top = top;
            self.dirty = true;
        }
        if let Some(cmd) = action {
            self.mini_action(cmd);
        }
        if close {
            self.mini = None;
        }
        if show || (close && self.hidden) {
            self.show_window(ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mini_mode_rows_keep_order_and_render_large_and_unknown_sizes() {
        let mut items: Vec<_> = (1..=4)
            .map(|id| {
                Item::new(
                    id,
                    "https://example.org/test".parse().unwrap(),
                    "test".into(),
                    model::Category::of("test"),
                )
            })
            .collect();
        for item in &mut items {
            item.status = Status::Stopped;
        }
        items[1].status = Status::Complete;
        items[0].size = Some(1 << 44);
        items[0].downloaded = 1 << 43;
        items[2].status = Status::Error;
        let mut mini = Mini::default();
        mini.followed.extend([3, 2, 1]);
        let rows = mini.rows(&items);
        assert_eq!(rows.iter().map(|i| i.id).collect::<Vec<_>>(), [1, 3]);
        assert_eq!(rows[0].fraction(), Some(0.5));
        let ctx = egui::Context::default();
        for width in [MIN[0], 780.] {
            let mut output = ctx.run_ui(Default::default(), |ui| {
                ui.set_width(width);
                for item in &rows {
                    assert!(row(ui, item).is_none());
                }
            });
            output.textures_delta.clear();
            assert!(!output.shapes.is_empty());
        }
    }
}
