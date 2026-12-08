use std::path::PathBuf;

use egui::{Pos2, Ui, pos2};

use crate::creators::{DEFAULT_MINUTES, Kind, Profile};
use crate::dialogs::{self, Outcome};
use crate::i18n::{mark, t};
use crate::winui::{self, ButtonKind, r};

const SIZE: [f32; 2] = [600.0, 355.0];

pub struct Dialog {
    selected: Option<u64>,
    default_folder: PathBuf,
    address: String,
    kind: Kind,
    folder: String,
    minutes: String,
    include: String,
    exclude: String,
    use_browser_login: bool,
    removing: Option<(u64, dialogs::Confirm)>,
    helpers: Option<crate::helpers::Programs>,
}

impl Dialog {
    pub fn new(folder: PathBuf) -> Self {
        Self {
            selected: None,
            folder: folder.display().to_string(),
            default_folder: folder,
            address: String::new(),
            kind: Kind::Video,
            minutes: DEFAULT_MINUTES.to_string(),
            include: String::new(),
            exclude: String::new(),
            use_browser_login: false,
            removing: None,
            helpers: None,
        }
    }

    fn select(&mut self, profile: Option<&Profile>) {
        if let Some(profile) = profile {
            self.selected = Some(profile.id);
            self.address = profile.url.to_string();
            self.kind = profile.kind;
            self.folder = profile.folder.display().to_string();
            self.minutes = profile.minutes.to_string();
            self.include = profile.include.clone();
            self.exclude = profile.exclude.clone();
            self.use_browser_login = profile.use_browser_login;
        } else {
            *self = Self::new(self.default_folder.clone());
        }
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        profiles: &mut Vec<Profile>,
        busy: Option<u64>,
        rt: &tokio::runtime::Handle,
    ) -> Outcome<()> {
        let mut changed = false;
        let out = dialogs::window(
            ctx,
            "saved-creators",
            "Saved creators",
            dialogs::fluent_shell_size(SIZE),
            true,
            winui::BG(),
            |ui, origin| {
                let origin = dialogs::fluent_shell_origin(
                    ui,
                    origin,
                    SIZE,
                    "Saved creators",
                    "Check creator profiles for new downloads",
                );
                self.body(ui, origin, profiles, busy, &mut changed)
            },
        );
        if let Some(helpers) = &mut self.helpers
            && !matches!(helpers.show(ctx, rt), Outcome::Open)
        {
            self.helpers = None;
        }
        if let Some((id, confirm)) = &mut self.removing {
            match confirm.show(ctx) {
                Outcome::Open => {}
                Outcome::Closed => self.removing = None,
                Outcome::Done(()) => {
                    profiles.retain(|profile| profile.id != *id);
                    self.select(None);
                    changed = true;
                }
            }
        }
        if changed { Outcome::Done(()) } else { out }
    }

    fn body(
        &mut self,
        ui: &mut Ui,
        o: Pos2,
        profiles: &mut Vec<Profile>,
        busy: Option<u64>,
        changed: &mut bool,
    ) -> Outcome<()> {
        let names: Vec<_> = std::iter::once(t("New creator profile"))
            .chain(profiles.iter().map(|p| p.url.as_str()))
            .collect();
        let selected = profiles
            .iter()
            .position(|p| Some(p.id) == self.selected)
            .map_or(0, |i| i + 1);
        if let Some(index) = winui::combo_light(
            ui,
            r(o, 12.0, 12.0, 576.0, 23.0),
            &names,
            selected,
            true,
            "creator-profile",
        ) {
            self.select(index.checked_sub(1).and_then(|index| profiles.get(index)));
        }
        let can_edit = self.selected.is_none() || self.selected != busy;
        let p = ui.painter().clone();
        let label = |ui: &Ui, y, caption| {
            winui::fit(
                ui,
                &p,
                o.x + 12.0,
                o.y + y,
                caption,
                winui::TEXT(),
                o.x + 170.0,
                ("creator-label", y as i32),
            );
        };
        label(ui, 61.0, t("Creator profile address"));
        winui::edit(
            ui,
            r(o, 176.0, 48.0, 412.0, 22.0),
            &mut self.address,
            can_edit,
            false,
        );
        label(ui, 91.0, t("Media type"));
        if let Some(index) = winui::combo_light(
            ui,
            r(o, 176.0, 78.0, 412.0, 22.0),
            &[t("Videos (yt-dlp)"), t("Instagram or X posts (gallery-dl)")],
            usize::from(self.kind == Kind::Gallery),
            can_edit,
            "creator-kind",
        ) {
            self.kind = if index == 0 {
                Kind::Video
            } else {
                Kind::Gallery
            };
        }
        for (y, caption, value, width) in [
            (108.0, t("Save to"), &mut self.folder, 380.0),
            (138.0, t("Check every (minutes)"), &mut self.minutes, 96.0),
            (168.0, t("Include text"), &mut self.include, 412.0),
            (198.0, t("Exclude text"), &mut self.exclude, 412.0),
        ] {
            label(ui, y + 13.0, caption);
            winui::edit(ui, r(o, 176.0, y, width, 22.0), value, can_edit, false);
        }
        if button(ui, o, 565.0, 108.0, 23.0, "...", can_edit, false) {
            let folder = PathBuf::from(&self.folder);
            winui::start_pick(ui.ctx(), "creator-folder", move || {
                rfd::FileDialog::new().set_directory(folder).pick_folder()
            });
        }
        if let Some(folder) = winui::picked(ui.ctx(), "creator-folder") {
            self.folder = folder.display().to_string();
        }
        let new_id = || profiles.iter().map(|p| p.id).chain(busy).max().unwrap_or(0) + 1;
        if self.kind == Kind::Gallery {
            winui::checkbox(
                ui,
                pos2(o.x + 176.0, o.y + 227.0),
                &mut self.use_browser_login,
                "Use the browser selected in Sites Logins",
                can_edit,
            );
        }
        let draft = self.minutes.trim().parse().ok().and_then(|minutes| {
            let mut profile = Profile::new(
                self.selected.unwrap_or_else(new_id),
                &self.address,
                self.kind,
                PathBuf::from(self.folder.trim()),
                minutes,
                self.include.clone(),
                self.exclude.clone(),
            )?;
            profile.use_browser_login = self.kind == Kind::Gallery && self.use_browser_login;
            Some(profile)
        });
        let duplicate = draft.as_ref().is_some_and(|draft| {
            profiles
                .iter()
                .any(|p| p.id != draft.id && p.kind == draft.kind && p.url == draft.url)
        });
        let live = profiles.iter().find(|p| Some(p.id) == self.selected);
        let status = if duplicate {
            t("This creator is already saved.").into()
        } else if draft.is_none() && !self.address.trim().is_empty() {
            t("Enter a supported profile address, an absolute folder, and 1 to 10080 minutes.")
                .into()
        } else if !can_edit {
            t("Checking for new posts...").into()
        } else if let Some(error) = live.and_then(|p| p.error.as_ref()) {
            error.clone()
        } else if live.is_some_and(|p| !p.enabled) {
            t("Creator checks are paused.").into()
        } else if let Some(time) = live
            .and_then(|p| p.checked)
            .and_then(|time| chrono::DateTime::from_timestamp(time, 0))
        {
            crate::i18n::fmt(
                t("Last check: {time}"),
                &[(
                    "time",
                    &time
                        .with_timezone(&chrono::Local)
                        .format("%Y-%m-%d %H:%M")
                        .to_string(),
                )],
            )
        } else {
            t("The first check records existing posts.").into()
        };
        winui::fit(
            ui,
            &p,
            o.x + 12.0,
            o.y + 249.0,
            &status,
            winui::TEXT(),
            o.x + 588.0,
            "creator-status",
        );
        let saved = live.is_some();
        let enabled = live.is_some_and(|p| p.enabled);
        if button(
            ui,
            o,
            12.0,
            275.0,
            108.0,
            mark("Check now"),
            saved && enabled && can_edit,
            false,
        ) && let Some(profile) = profiles.iter_mut().find(|p| Some(p.id) == self.selected)
        {
            profile.checked = None;
            *changed = true;
        }
        let toggle = if enabled {
            mark("Pause")
        } else {
            mark("Resume")
        };
        if button(ui, o, 128.0, 275.0, 108.0, toggle, saved, false)
            && let Some(profile) = profiles.iter_mut().find(|p| Some(p.id) == self.selected)
        {
            profile.enabled = !profile.enabled;
            *changed = true;
        }
        if button(ui, o, 244.0, 275.0, 108.0, "Remove", saved, false)
            && let Some(id) = self.selected
        {
            self.removing = Some((
                id,
                dialogs::Confirm::new(
                    mark("Remove saved creator"),
                    t("Remove this profile and its seen history? Its downloads stay in the list.")
                        .into(),
                ),
            ));
        }
        if button(
            ui,
            o,
            410.0,
            320.0,
            85.0,
            "Save",
            can_edit && draft.is_some() && !duplicate,
            true,
        ) && let Some(draft) = draft
        {
            self.selected = Some(draft.id);
            if let Some(previous) = profiles.iter_mut().find(|p| p.id == draft.id) {
                previous.update(draft);
                self.select(Some(previous));
            } else {
                self.select(Some(&draft));
                profiles.push(draft);
            }
            *changed = true;
        }
        if button(ui, o, 12.0, 320.0, 104.0, "Helpers...", true, false) {
            self.helpers = Some(crate::helpers::Programs::new());
        }
        if button(ui, o, 503.0, 320.0, 85.0, "Close", true, false)
            || winui::escape_pressed(ui) && self.removing.is_none()
        {
            return Outcome::Closed;
        }
        Outcome::Open
    }
}

#[allow(clippy::too_many_arguments)]
fn button(
    ui: &mut Ui,
    o: Pos2,
    x: f32,
    y: f32,
    width: f32,
    label: &str,
    enabled: bool,
    default: bool,
) -> bool {
    let kind = match (enabled, default) {
        (false, _) => ButtonKind::Disabled,
        (true, true) => ButtonKind::Default,
        (true, false) => ButtonKind::Normal,
    };
    winui::button(ui, r(o, x, y, width, 22.0), label, kind, false, None).clicked()
}
