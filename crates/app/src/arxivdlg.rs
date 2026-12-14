//! Choose the files to download for an arXiv article.

use std::path::{Path, PathBuf};

use egui::{Ui, pos2};

use crate::dialogs::{self, CreateFolder, Outcome};
use crate::winui::{self, ButtonKind, r};

const FILES: [(&str, &str, &str); 3] = [
    (crate::i18n::mark("PDF"), "pdf", "pdf"),
    (crate::i18n::mark("Source archive"), "src", "tar.gz"),
    (crate::i18n::mark("BibTeX citation"), "bibtex", "bib"),
];

pub struct ArxivDialog {
    id: String,
    selected: [bool; FILES.len()],
    folder: String,
    asking: Option<(CreateFolder, Added)>,
}

pub struct Added {
    pub files: Vec<(url::Url, String)>,
    pub folder: PathBuf,
    pub now: bool,
}

fn selected_files(id: &str, selected: [bool; FILES.len()]) -> Vec<(url::Url, String)> {
    let stem = format!("arXiv-{}", id.replace('/', "-"));
    FILES
        .iter()
        .zip(selected)
        .filter(|(_, chosen)| *chosen)
        .map(|((_, route, ext), _)| {
            let url = url::Url::parse(&format!("https://arxiv.org/{route}/{id}"))
                .expect("validated arXiv identifier");
            (url, format!("{stem}.{ext}"))
        })
        .collect()
}

impl ArxivDialog {
    pub fn new(id: &str, folder: &Path) -> Self {
        Self {
            id: id.to_owned(),
            selected: [true, false, false],
            folder: dialogs::display_path(folder),
            asking: None,
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Outcome<Added> {
        let title = crate::i18n::mark("Download arXiv paper");
        let size = [450.0, 209.0];
        let out = dialogs::window(
            ctx,
            "arxiv-download",
            title,
            dialogs::fluent_shell_size(size),
            false,
            winui::LIGHT_BG(),
            |ui, origin| {
                let o = dialogs::fluent_shell_origin(
                    ui,
                    origin,
                    size,
                    title,
                    crate::i18n::mark("Choose the files to save"),
                );
                let p = ui.painter().clone();
                winui::fit(
                    ui,
                    &p,
                    o.x + 11.0,
                    o.y + 23.0,
                    &format!("arXiv:{}", self.id),
                    winui::TEXT(),
                    o.x + 439.0,
                    "arxiv-id",
                );
                for (index, ((label, _, _), checked)) in
                    FILES.iter().zip(&mut self.selected).enumerate()
                {
                    winui::checkbox_until(
                        ui,
                        pos2(o.x + 11.0, o.y + 34.0 + index as f32 * 26.0),
                        checked,
                        label,
                        true,
                        Some(o.x + 439.0),
                    );
                }
                let label = crate::i18n::t("Save to");
                winui::fit(
                    ui,
                    &p,
                    o.x + 11.0,
                    o.y + 121.0,
                    label,
                    winui::TEXT(),
                    o.x + 439.0,
                    "arxiv-save-to",
                );
                winui::edit(
                    ui,
                    r(o, 11.0, 129.0, 392.0, 21.0),
                    &mut self.folder,
                    true,
                    false,
                );
                if winui::button(
                    ui,
                    r(o, 411.0, 129.0, 28.0, 21.0),
                    "...",
                    ButtonKind::Normal,
                    false,
                    None,
                )
                .clicked()
                {
                    let from = self.folder.clone();
                    winui::start_pick(ui.ctx(), "arxiv-folder", move || {
                        rfd::FileDialog::new().set_directory(from).pick_folder()
                    });
                }
                if let Some(path) = winui::picked(ui.ctx(), "arxiv-folder") {
                    self.folder = dialogs::display_path(&path);
                }
                self.buttons(ui, o)
            },
        );
        let folder = dialogs::resolve_path(&self.folder);
        let out = match out {
            Outcome::Open => Outcome::Open,
            Outcome::Closed => Outcome::Closed,
            Outcome::Done(now) => Outcome::Done(Added {
                files: selected_files(&self.id, self.selected),
                folder: folder.clone(),
                now,
            }),
        };
        dialogs::ensure_folder(ctx, &mut self.asking, out, &folder)
    }

    fn buttons(&self, ui: &mut Ui, o: egui::Pos2) -> Outcome<bool> {
        let ready = self.selected.contains(&true) && !self.folder.trim().is_empty();
        let labels = [("Download Now", 105.0), ("Later", 73.0), ("Cancel", 73.0)];
        let positions = winui::buttons_to_right(ui.painter(), 439.0, 8.0, &labels, 428.0);
        let [now, later, cancel] = std::array::from_fn(|index| {
            let (x, width) = positions[index];
            let kind = match index {
                0 | 1 if !ready => ButtonKind::Disabled,
                0 => ButtonKind::Default,
                _ => ButtonKind::Normal,
            };
            winui::button(
                ui,
                r(o, x, 176.0, width, 21.0),
                labels[index].0,
                kind,
                false,
                None,
            )
            .clicked()
        });
        if cancel || (self.asking.is_none() && winui::escape_pressed(ui)) {
            Outcome::Closed
        } else if ready && (now || later || winui::enter_pressed(ui)) {
            Outcome::Done(!later)
        } else {
            Outcome::Open
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_artifacts_share_the_article_version_and_safe_filenames() {
        let files = selected_files("hep-th/9901001v2", [false, true, true]);
        let actual: Vec<_> = files
            .iter()
            .map(|(u, n)| (u.as_str(), n.as_str()))
            .collect();
        assert_eq!(
            actual,
            [
                (
                    "https://arxiv.org/src/hep-th/9901001v2",
                    "arXiv-hep-th-9901001v2.tar.gz"
                ),
                (
                    "https://arxiv.org/bibtex/hep-th/9901001v2",
                    "arXiv-hep-th-9901001v2.bib"
                ),
            ]
        );
    }
}
