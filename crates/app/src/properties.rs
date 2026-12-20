//! File Properties (double-click / right-click → Properties;
//! notes/ui-spec/scheduler-and-misc.md §5). Light in both modes, as IDM's.

use std::path::{Path, PathBuf};

use egui::{Pos2, Ui, vec2};

use crate::chrome::{IconKey, ShellIcons};
use crate::dialogs::{Outcome, window};
use crate::model::{Item, Status};
use crate::winui::{self, ButtonKind, LIGHT_BG, LIGHT_TEXT, r, text};

/// What OK changes.
pub struct Changes {
    pub connection: Option<sdl_engine::siterules::SiteRule>,
    pub id: u64,
    pub description: String,
    pub referer: Option<String>,
    pub login: Option<(String, String)>,
    /// A new address for a download that isn't finished (Refresh download address).
    pub address: Option<url::Url>,
    pub mirrors: Option<Vec<url::Url>>,
    pub parallel_mirrors: bool,
    pub renew_from_page: bool,
    /// Move the file (finished) or its destination (not started) into this folder.
    pub move_to: Option<PathBuf>,
    /// "Through …" changed (#44): downloaded directly (true) or through the account again.
    pub direct: Option<bool>,
}

pub struct Properties {
    connection: Option<sdl_engine::siterules::SiteRule>,
    editor: Option<crate::options::requests::Edit>,
    pub id: u64,
    address: String,
    renew_from_page: bool,
    mirror_urls: String,
    parallel_mirrors: bool,
    mirrors: Option<Vec<url::Url>>,
    description: String,
    referer: String,
    login: String,
    password: String,
    move_to: Option<PathBuf>,
    error: Option<String>,
    /// The debrid accounts (#44): "Through …" shows while one takes the address.
    route: crate::debrid::Route,
    direct: bool,
    files_requested: bool,
}

impl Properties {
    pub fn new(item: &Item, route: crate::debrid::Route) -> Self {
        let (login, password) = item.login.clone().unwrap_or_default();
        Properties {
            id: item.id,
            connection: item
                .connection
                .clone()
                .filter(|rule| rule.site == item.url.origin().ascii_serialization())
                .map(|mut rule| {
                    rule.site.clear();
                    rule
                }),
            editor: None,
            address: item.url.to_string(),
            mirror_urls: item
                .mirrors
                .iter()
                .map(url::Url::as_str)
                .collect::<Vec<_>>()
                .join("\n"),
            mirrors: None,
            parallel_mirrors: !item.mirrors_fallback_only,
            renew_from_page: item.renew_from_page,
            description: item.description.clone(),
            referer: item.context.referer.clone().unwrap_or_default(),
            login,
            password,
            move_to: None,
            error: None,
            route,
            direct: item.direct,
            files_requested: false,
        }
    }

    pub fn take_files_requested(&mut self) -> bool {
        std::mem::take(&mut self.files_requested)
    }

    /// `item` is read every frame, so status and size stay live.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        icons: &mut ShellIcons,
        item: &Item,
        limit: u32,
    ) -> Outcome<Changes> {
        if let Some(edit) = &mut self.editor {
            if item.live.is_some() || item.status == Status::Complete {
                self.editor = None;
            } else {
                match edit.show(ctx, limit) {
                    Outcome::Open => return Outcome::Open,
                    Outcome::Done(mut rules) => {
                        self.connection = rules.pop().filter(|r| *r != Default::default())
                    }
                    Outcome::Closed => {}
                }
                self.editor = None;
                return Outcome::Open;
            }
        }
        let outcome = window(
            ctx,
            &format!("properties-{}", self.id),
            "File Properties",
            [477.0, if mirror_editor(item) { 559.0 } else { 420.0 }],
            false,
            LIGHT_BG(),
            |ui, o| self.body(ui, o, icons, item),
        );
        match outcome {
            Outcome::Done(()) => {
                let address = sdl_engine::parse_url(self.address.trim())
                    .ok()
                    .filter(|u| *u != item.url);
                let referer = self.referer.trim();
                Outcome::Done(Changes {
                    connection: self.connection.clone(),
                    id: self.id,
                    description: self.description.clone(),
                    referer: (!referer.is_empty()).then(|| referer.to_owned()),
                    login: (!self.login.is_empty())
                        .then(|| (self.login.clone(), self.password.clone())),
                    address,
                    mirrors: self.mirrors.take(),
                    parallel_mirrors: self.parallel_mirrors,
                    renew_from_page: self.renew_from_page,
                    move_to: self.move_to.take(),
                    direct: (self.direct != item.direct).then_some(self.direct),
                })
            }
            Outcome::Closed => Outcome::Closed,
            Outcome::Open => Outcome::Open,
        }
    }

    fn body(&mut self, ui: &mut Ui, o: Pos2, icons: &mut ShellIcons, item: &Item) -> Outcome<()> {
        let p = ui.painter().clone();
        let complete = item.status == Status::Complete;
        let running = item.live.is_some();
        // The address can be replaced while the download isn't finished or running.
        let editable = !complete && !running;
        let show_mirrors = mirror_editor(item);
        let ext = Path::new(&item.file_name)
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        icons.paint(ui, IconKey::ExtLarge(ext.clone()), o + vec2(11.0, 11.0));
        let fit = |ui: &mut Ui, x: f32, base: f32, s: &str| {
            let (rect, cut) =
                winui::text_fit(&p, o.x + x, o.y + base, s, LIGHT_TEXT(), o.x + 466.0);
            winui::copyable(ui, rect, ("props", base as i32), s, cut);
        };
        fit(ui, 87.0, 31.0, &item.file_name);
        winui::etched_h(&p, o.x + 11.0, o.y + 50.0, 456.0);
        let size = item.size.map_or_else(String::new, |s| {
            crate::i18n::fmt(
                crate::i18n::t("{size} ({bytes} Bytes)"),
                &[
                    ("size", &crate::dialogs::dialog_size(s)),
                    ("bytes", &crate::i18n::integer(s)),
                ],
            )
        });
        // The values' column: IDM's 87, or after the widest label when a translation is longer
        // (the boxes keep their right edges).
        let col = [
            "Type:",
            "Status:",
            "Size:",
            "Save To:",
            "Address:",
            "Description:",
            "Referer:",
            "Server:",
        ]
        .iter()
        .map(|l| 11.0 + winui::text_width(&p, crate::i18n::t(l)).ceil() + 6.0)
        .fold(87.0_f32, f32::max);
        for (label, base, value) in [
            // i18n: label before the kind of file ("ZIP File")
            (
                crate::i18n::mark("Type:"),
                69.0,
                file_type(&item.file_name, &ext),
            ),
            // i18n: label before the download's state
            (crate::i18n::mark("Status:"), 88.0, item.status_text()),
            (crate::i18n::mark("Size:"), 108.0, size),
        ] {
            text(
                &p,
                o.x + 11.0,
                o.y + base,
                crate::i18n::t(label),
                LIGHT_TEXT(),
            );
            fit(ui, col, base, &value);
        }
        // Where its server was (#140): as the last run saw it, or the running one sees it.
        // i18n: label before where a download's server is (its country and round trip)
        text(
            &p,
            o.x + 11.0,
            o.y + 128.0,
            crate::i18n::t("Server:"),
            LIGHT_TEXT(),
        );
        let seen = item
            .snap
            .as_ref()
            .and_then(|s| s.server.as_ref())
            .map(crate::whereis::Seen::from)
            .or_else(|| item.server.clone());
        if item.torrent.is_some()
            || item.video.is_some()
            || item.gallery.is_some()
            || item.zip_pick.is_some()
        {
            // i18n: Properties, where a download's server is: a torrent, a video or a gallery has no single server of SDL's own
            fit(
                ui,
                col,
                128.0,
                crate::i18n::t("not one server (peers, or a helper's)"),
            );
        } else if seen.is_some() {
            crate::whereis::line(
                ui,
                o.x + col,
                o.y + 128.0,
                o.x + 466.0,
                seen.as_ref(),
                &format!("props-{}", self.id),
            );
        } else {
            // i18n: Properties, where a download's server is: not seen yet (it hasn't run)
            fit(ui, col, 128.0, crate::i18n::t("known once it has run"));
        }

        text(
            &p,
            o.x + 11.0,
            o.y + 155.0,
            crate::i18n::t("Save To:"),
            LIGHT_TEXT(),
        );
        let dest = match &self.move_to {
            Some(dir) => dir.join(&item.file_name),
            None => item.dest.clone(),
        };
        readonly(
            ui,
            r(o, col, 140.0, 383.0 - col, 23.0),
            &dest.display().to_string(),
        );
        // Moving: a finished file is moved; one that hasn't started gets a new destination.
        let scanning = item.scan_pending.is_some();
        let movable = !running && !scanning && (complete || item.downloaded == 0);
        let pick = winui::button_light(
            ui,
            r(o, 393.0, 141.0, 73.0, 21.0),
            // i18n: verb: move the file to another folder
            "Move",
            if movable {
                ButtonKind::Normal
            } else {
                ButtonKind::Disabled
            },
            false,
        );
        let pick = winui::why_disabled(
            pick,
            !movable,
            if scanning {
                crate::i18n::mark("Wait for the malware scan to finish")
            } else if running {
                // i18n: tooltip of the greyed Move button in File Properties
                crate::i18n::mark("Pause the download first")
            } else {
                // i18n: tooltip of the greyed Move button in File Properties
                crate::i18n::mark("Only a finished download, or one not started yet, can be moved")
            },
        )
        .clicked();
        if pick && movable {
            let title = crate::i18n::t("Move to folder").to_owned();
            let from = item.dest.parent().unwrap_or(Path::new(".")).to_path_buf();
            winui::start_pick(ui.ctx(), &format!("move-to-{}", self.id), move || {
                rfd::FileDialog::new()
                    .set_title(title)
                    .set_directory(from)
                    .pick_folder()
            });
        }
        if let Some(dir) = winui::picked(ui.ctx(), &format!("move-to-{}", self.id)) {
            self.move_to = Some(dir);
        }

        text(
            &p,
            o.x + 11.0,
            o.y + 186.0,
            crate::i18n::t("Address:"),
            LIGHT_TEXT(),
        );
        if editable {
            let edit = winui::edit_light(
                ui,
                r(o, col, 171.0, 467.0 - col, 23.0),
                &mut self.address,
                true,
                false,
            );
            if edit.changed() {
                self.error = None;
            }
        } else {
            readonly(ui, r(o, col, 171.0, 467.0 - col, 23.0), &self.address);
        }
        text(
            &p,
            o.x + 11.0,
            o.y + 217.0,
            crate::i18n::t("Description:"),
            LIGHT_TEXT(),
        );
        winui::edit_light(
            ui,
            r(o, col, 202.0, 467.0 - col, 23.0),
            &mut self.description,
            true,
            false,
        );
        winui::etched_h(&p, o.x + 11.0, o.y + 233.0, 456.0);
        text(
            &p,
            o.x + 11.0,
            o.y + 251.0,
            crate::i18n::t("The web page from which this file was obtained:"),
            LIGHT_TEXT(),
        );
        // i18n: the web page is not known
        let page = item
            .context
            .referer
            .as_deref()
            .unwrap_or(crate::i18n::t("Unknown"));
        fit(ui, 11.0, 266.0, page);
        winui::checkbox_light_until(
            ui,
            o + vec2(11.0, 269.0),
            &mut self.renew_from_page,
            "Renew expired links from the Referer page",
            editable,
            Some(o.x + 467.0),
        );
        winui::etched_h(&p, o.x + 11.0, o.y + 289.0, 456.0);
        // i18n: HTTP term (sic): the page the download was started from
        text(
            &p,
            o.x + 11.0,
            o.y + 308.0,
            crate::i18n::t("Referer:"),
            LIGHT_TEXT(),
        );
        winui::edit_light(
            ui,
            r(o, col, 291.0, 467.0 - col, 23.0),
            &mut self.referer,
            editable,
            false,
        );
        // i18n: noun: label before the user name
        winui::text_right(
            &p,
            o.x + 110.0,
            o.y + 336.0,
            crate::i18n::t("Login"),
            LIGHT_TEXT(),
        );
        winui::edit_light(
            ui,
            r(o, 120.0, 321.0, 189.0, 21.0),
            &mut self.login,
            editable,
            false,
        );
        winui::text_right(
            &p,
            o.x + 110.0,
            o.y + 363.0,
            crate::i18n::t("Password"),
            LIGHT_TEXT(),
        );
        password(
            ui,
            r(o, 120.0, 350.0, 189.0, 21.0),
            &mut self.password,
            editable,
        );
        // Through a debrid account (#44), beside the login: unticked, downloaded directly. It
        // changes while the download isn't running or finished.
        if let Some(service) = self.route.service(&item.url) {
            let mut on = !self.direct;
            let caption = crate::i18n::fmt(
                // i18n: File Properties: a check box beside the login, ticked when the download goes through the user's debrid account; {service} the service, "Real-Debrid". Unticked: downloaded directly
                crate::i18n::t("Through {service}"),
                &[("service", service)],
            );
            winui::checkbox_light_until(
                ui,
                o + vec2(322.0, 329.0),
                &mut on,
                &caption,
                editable,
                Some(o.x + 467.0),
            );
            self.direct = !on;
        }
        winui::etched_h(&p, o.x + 11.0, o.y + 378.0, 456.0);
        if !complete {
            let last = item.last_try.clone().unwrap_or_default();
            let last_try = crate::i18n::fmt(
                // i18n: {last} = the date and time of the last attempt to download
                crate::i18n::t("Last try  {last}"),
                &[("last", &last)],
            );
            fit(ui, 11.0, 396.0, &last_try);
        }
        // The dialog's own error (a bad address) takes the Result line's place while it lasts.
        if let Some(e) = &self.error {
            winui::fit(
                ui,
                &p,
                o.x + 11.0,
                o.y + 415.0,
                e,
                winui::ERROR(),
                o.x + 250.0,
                "props-error",
            );
        } else if !complete {
            let result = item.error.clone().unwrap_or_else(|| item.status_text());
            let x1 = o.x + 250.0;
            let (rect, cut) = winui::text_fit(
                &p,
                o.x + 11.0,
                o.y + 415.0,
                &crate::i18n::fmt(
                    // i18n: {result} = how the last attempt ended (a status or an error message)
                    crate::i18n::t("Result: {result}"),
                    &[("result", &result)],
                ),
                LIGHT_TEXT(),
                x1,
            );
            if cut {
                winui::full_on_hover(ui, rect, "props-result", &result);
            }
        }
        // As wide as its label in this language (#192), into the room before OK.
        let (open_x, open_w) = winui::button_row_from_left(
            &ui.painter().clone(),
            &[("Open", 259.0, 73.0)],
            8.0,
            385.0,
            120.0,
        )[0];
        let open = winui::button_light(
            ui,
            r(o, open_x, 390.0, open_w, 21.0),
            // i18n: verb: opens the file
            "Open",
            if complete {
                ButtonKind::Normal
            } else {
                ButtonKind::Disabled
            },
            false,
        );
        let open = winui::why_disabled(
            open,
            !complete,
            // i18n: tooltip of the greyed Open button in File Properties
            "The download isn't complete yet",
        )
        .clicked();
        if open && complete {
            crate::dialogs::open_file(&item.dest);
        }
        if editable
            && connection_editor(item)
            && winui::button_light(
                ui,
                r(o, 11.0, 390.0, 139.0, 21.0),
                "Connection...",
                ButtonKind::Normal,
                false,
            )
            .clicked()
        {
            self.editor = Some(crate::options::requests::Edit::download(
                self.id,
                self.connection.as_ref(),
            ));
            return Outcome::Open;
        }
        if item.torrent.is_some()
            && winui::button_light(
                ui,
                r(o, 170.0, 390.0, 78.0, 21.0),
                // i18n: File Properties button that opens the selected torrent's file list
                "Files...",
                ButtonKind::Normal,
                false,
            )
            .clicked()
        {
            self.files_requested = true;
        }
        let ok = winui::button_light(
            ui,
            r(o, 393.0, 390.0, 73.0, 21.0),
            "OK",
            ButtonKind::Default,
            false,
        )
        .clicked();
        let mut editing_mirrors = false;
        if show_mirrors {
            winui::etched_h(&p, o.x + 11.0, o.y + 427.0, 456.0);
            text(
                &p,
                o.x + 11.0,
                o.y + 449.0,
                crate::i18n::t("Mirror URLs (one per line, in fallback order)"),
                LIGHT_TEXT(),
            );
            editing_mirrors = winui::multiline_light(
                ui,
                r(o, 11.0, 456.0, 455.0, 47.0),
                &mut self.mirror_urls,
                "props-mirrors",
                editable,
            )
            .has_focus();
            winui::checkbox_light_until(
                ui,
                o + vec2(11.0, 510.0),
                &mut self.parallel_mirrors,
                "Download parts from verified mirrors in parallel",
                editable,
                Some(o.x + 467.0),
            );
            fit(
                ui,
                11.0,
                548.0,
                crate::i18n::t("Set a trusted SHA-256 or SHA-512 hash in Verify checksum."),
            );
        }
        let address_ok = !editable
            || sdl_engine::parse_url(self.address.trim()).is_ok_and(|u| {
                sdl_engine::supported(&u) && (u.scheme() == "ed2k") == (item.url.scheme() == "ed2k")
            });
        if winui::escape_pressed(ui) {
            Outcome::Closed
        } else if ok || (!editing_mirrors && winui::enter_pressed(ui)) {
            if address_ok {
                if show_mirrors && editable {
                    match parse_mirrors(&self.mirror_urls, &self.address) {
                        Some(mirrors)
                            if mirrors.is_empty()
                                || item
                                    .checksum
                                    .as_ref()
                                    .is_some_and(sdl_engine::download::is_mirror_checksum) =>
                        {
                            self.mirrors = Some(mirrors);
                        }
                        Some(_) => {
                            self.error = Some(
                                crate::i18n::t(
                                    "Set a trusted SHA-256 or SHA-512 hash in Verify checksum.",
                                )
                                .into(),
                            );
                            return Outcome::Open;
                        }
                        None => {
                            self.error = Some(crate::i18n::t("Enter distinct HTTP(S) mirror URLs. HTTPS downloads require HTTPS mirrors.").into());
                            return Outcome::Open;
                        }
                    }
                }
                Outcome::Done(())
            } else {
                self.error =
                    Some(crate::i18n::t("The address must be an http(s) or ftp(s) address").into());
                Outcome::Open
            }
        } else {
            Outcome::Open
        }
    }
}

fn mirror_editor(item: &Item) -> bool {
    connection_editor(item) && item.context.post.is_none()
}

pub(crate) fn connection_editor(item: &Item) -> bool {
    matches!(item.url.scheme(), "http" | "https")
        && item.video.is_none()
        && item.gallery.is_none()
        && item.zip_pick.is_none()
        && item.torrent.is_none()
        && item.remote.is_none()
        && item.site.is_none()
        && item.huggingface.is_none()
}

fn parse_mirrors(text: &str, address: &str) -> Option<Vec<url::Url>> {
    let mut lines = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .peekable();
    if lines.peek().is_none() {
        return Some(Vec::new());
    }
    let primary = url::Url::parse(address.trim()).ok()?;
    if !matches!(primary.scheme(), "http" | "https") {
        return None;
    }
    let mut seen = std::collections::HashSet::from([primary.clone()]);
    lines
        .map(|line| {
            let url = url::Url::parse(line).ok()?;
            (sdl_engine::download::is_mirror_url(&url)
                && (primary.scheme() != "https" || url.scheme() == "https")
                && seen.insert(url.clone()))
            .then_some(url)
        })
        .collect()
}

/// Windows' name for the file type ("BIN File", "Compressed (zipped) Folder").
fn file_type(name: &str, ext: &str) -> String {
    #[cfg(windows)]
    if let Some(t) = crate::win32::type_name(name) {
        return t;
    }
    let _ = name;
    if ext.is_empty() {
        // i18n: noun: a file of no known type
        crate::i18n::t("File").into()
    } else {
        crate::i18n::fmt(
            // i18n: a kind of file, by its extension: {ext} = "ZIP", "PDF"…
            crate::i18n::t("{ext} File"),
            &[("ext", &ext.to_ascii_uppercase())],
        )
    }
}

/// A read-only field holding a path or an address (left-to-right data): the shared one, so it
/// can be copied.
fn readonly(ui: &mut Ui, rc: egui::Rect, value: &str) {
    winui::readonly_field(ui, rc, value, LIGHT_BG(), true, ("props", rc.top() as i32));
}

fn password(ui: &mut Ui, rc: egui::Rect, value: &mut String, enabled: bool) {
    winui::password_light_on(ui, rc, value, enabled, LIGHT_BG());
}

#[cfg(test)]
mod mirror_tests {
    use super::parse_mirrors;

    #[test]
    fn validates_mirror_urls_in_fallback_order() {
        let primary = "https://primary.test/file";
        let first = "https://one.test/file";
        let second = "https://two.test/file";
        let mirrors = parse_mirrors(&format!(" {first}\n\n{second} "), primary).unwrap();
        assert_eq!(mirrors[0].as_str(), first);
        assert_eq!(mirrors[1].as_str(), second);
        for invalid in [
            primary.to_owned(),
            format!("{first}\n{first}"),
            "http://one.test/file".into(),
            "https://user:password@one.test/file".into(),
            "https://one.test/file#fragment".into(),
            "ftp://one.test/file".into(),
        ] {
            assert!(parse_mirrors(&invalid, primary).is_none(), "{invalid}");
        }
        assert!(
            parse_mirrors(" ", "ftp://primary.test/file")
                .unwrap()
                .is_empty()
        );
    }
}
