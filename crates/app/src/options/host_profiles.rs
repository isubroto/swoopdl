use std::collections::HashSet;
use std::path::PathBuf;

use crate::dialogs::{Outcome, question};
use crate::i18n::{mark, t};
use crate::settings::{HostProfile, HostProxy};
use crate::winui::{self, ButtonKind, LIGHT_BG, LIGHT_TEXT, r};

#[derive(Default)]
struct Fields {
    host: String,
    folder: String,
    queue: String,
    speed: String,
    connections: String,
    retries: String,
    proxy: usize,
    address: String,
}

impl From<&HostProfile> for Fields {
    fn from(profile: &HostProfile) -> Self {
        let (proxy, address) = match &profile.proxy {
            HostProxy::Inherit => (0, String::new()),
            HostProxy::Direct => (1, String::new()),
            HostProxy::System => (2, String::new()),
            HostProxy::Manual(address) => (3, address.clone()),
        };
        Self {
            host: profile.host.clone(),
            folder: profile
                .folder
                .as_ref()
                .map_or_else(String::new, |p| p.display().to_string()),
            queue: profile.queue.clone().unwrap_or_default(),
            speed: profile
                .speed_kib
                .map_or_else(String::new, |n| n.to_string()),
            connections: profile
                .connections
                .map_or_else(String::new, |n| n.to_string()),
            retries: profile.retries.map_or_else(String::new, |n| n.to_string()),
            proxy,
            address,
        }
    }
}

fn optional<T: std::str::FromStr>(text: &str) -> Result<Option<T>, T::Err> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.parse()).transpose()
}

impl Fields {
    fn parse(&self, connection_limit: u32) -> Result<HostProfile, &'static str> {
        let pattern = self.host.trim().trim_end_matches('.');
        let (prefix, host) = pattern
            .strip_prefix("*.")
            .map_or(("", pattern), |h| ("*.", h));
        let host = url::Host::parse(host)
            .ok()
            .filter(|host| match host {
                url::Host::Domain(domain) => !domain.is_empty() && !domain.contains('*'),
                _ => prefix.is_empty(),
            })
            .ok_or(mark(
                "Enter a hostname or a wildcard such as *.example.com.",
            ))?;
        let speed: Option<u64> = optional(&self.speed)
            .ok()
            .filter(|speed: &Option<u64>| speed.is_none_or(|n| n > 0 && n <= u64::MAX / 1024))
            .ok_or(mark("Enter a positive speed limit in KiB/s."))?;
        let connections = optional(&self.connections)
            .ok()
            .filter(|count: &Option<u32>| count.is_none_or(|n| (1..=connection_limit).contains(&n)))
            .ok_or(mark("Enter a connection count within the allowed limit."))?;
        let retries =
            optional(&self.retries).map_err(|_| mark("Enter a non-negative retry count."))?;
        let address = self.address.trim();
        let proxy = match self.proxy {
            1 => HostProxy::Direct,
            2 => HostProxy::System,
            3 if HostProxy::valid_address(address) => HostProxy::Manual(address.to_owned()),
            3 => {
                return Err(mark(
                    "Enter an HTTP or SOCKS5 proxy URL without credentials.",
                ));
            }
            _ => HostProxy::Inherit,
        };
        let folder = self.folder.trim();
        Ok(HostProfile {
            host: format!("{prefix}{host}"),
            folder: (!folder.is_empty()).then(|| PathBuf::from(folder)),
            queue: (!self.queue.is_empty()).then(|| self.queue.clone()),
            speed_kib: speed,
            connections,
            retries,
            proxy,
        })
    }
}

pub(super) struct Edit {
    rows: Vec<Fields>,
    selected: usize,
    error: Option<&'static str>,
}

impl Edit {
    pub(super) fn new(profiles: &[HostProfile]) -> Self {
        Self {
            rows: profiles.iter().map(Fields::from).collect(),
            selected: 0,
            error: None,
        }
    }

    fn validate(&self, limit: u32) -> Result<Vec<HostProfile>, (usize, &'static str)> {
        let mut hosts = HashSet::new();
        self.rows
            .iter()
            .enumerate()
            .map(|(index, row)| {
                let profile = row.parse(limit).map_err(|error| (index, error))?;
                if !hosts.insert(profile.host.clone()) {
                    return Err((index, mark("A profile already exists for this host.")));
                }
                Ok(profile)
            })
            .collect()
    }

    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        queues: &[String],
        connection_limit: u32,
    ) -> Outcome<Vec<HostProfile>> {
        question(
            ctx,
            "host-profiles",
            "Per-host download profiles",
            [602.0, 386.0],
            false,
            LIGHT_BG(),
            |ui, o| {
                let painter = ui.painter().clone();
                let has_rows = !self.rows.is_empty();
                let mut hosts: Vec<_> = self
                    .rows
                    .iter()
                    .map(|row| {
                        if row.host.trim().is_empty() {
                            t("New profile")
                        } else {
                            row.host.as_str()
                        }
                    })
                    .collect();
                if hosts.is_empty() {
                    hosts.push(t("No profiles"));
                }
                if let Some(index) = winui::combo_light(
                    ui,
                    r(o, 16.0, 14.0, 398.0, 24.0),
                    &hosts,
                    self.selected,
                    has_rows,
                    "host-profiles-list",
                ) {
                    self.selected = index;
                    self.error = None;
                }
                if winui::button_light(
                    ui,
                    r(o, 424.0, 14.0, 76.0, 24.0),
                    "Add",
                    ButtonKind::Normal,
                    false,
                )
                .clicked()
                {
                    self.selected = self.rows.len();
                    self.rows.push(Fields::default());
                    self.error = None;
                }
                let delete = if has_rows {
                    ButtonKind::Normal
                } else {
                    ButtonKind::Disabled
                };
                if winui::button_light(ui, r(o, 510.0, 14.0, 76.0, 24.0), "Delete", delete, false)
                    .clicked()
                    && has_rows
                {
                    self.rows.remove(self.selected);
                    self.selected = self.selected.min(self.rows.len().saturating_sub(1));
                    self.error = None;
                }
                if let Some(row) = self.rows.get_mut(self.selected) {
                    for (label, y, value) in [
                        (t("Host pattern"), 57.0, &mut row.host),
                        (t("Download folder"), 89.0, &mut row.folder),
                        (t("Speed limit (KiB/s)"), 153.0, &mut row.speed),
                        (t("Max. connections"), 185.0, &mut row.connections),
                        (t("Retry count"), 217.0, &mut row.retries),
                    ] {
                        winui::text(&painter, o.x + 16.0, o.y + y + 17.0, label, LIGHT_TEXT());
                        winui::edit_light(ui, r(o, 198.0, y, 388.0, 24.0), value, true, false);
                    }
                    let mut queue_names = vec![t("Use default queue")];
                    queue_names.extend(queues.iter().map(String::as_str));
                    let queue_index = if row.queue.is_empty() {
                        0
                    } else {
                        queue_names
                            .iter()
                            .skip(1)
                            .position(|name| *name == row.queue)
                            .map_or_else(
                                || {
                                    queue_names.push(&row.queue);
                                    queue_names.len() - 1
                                },
                                |i| i + 1,
                            )
                    };
                    winui::text(&painter, o.x + 16.0, o.y + 138.0, t("Queue"), LIGHT_TEXT());
                    if let Some(index) = winui::combo_light(
                        ui,
                        r(o, 198.0, 121.0, 388.0, 24.0),
                        &queue_names,
                        queue_index,
                        true,
                        "host-profiles-queue",
                    ) {
                        row.queue = if index == 0 {
                            String::new()
                        } else {
                            queue_names[index].to_owned()
                        };
                    }
                    let modes = [
                        t("Use proxy settings"),
                        t("Direct"),
                        t("System"),
                        t("Manual"),
                    ];
                    winui::text(&painter, o.x + 16.0, o.y + 266.0, t("Proxy"), LIGHT_TEXT());
                    if let Some(mode) = winui::combo_light(
                        ui,
                        r(o, 198.0, 249.0, 388.0, 24.0),
                        &modes,
                        row.proxy,
                        true,
                        "host-profiles-proxy",
                    ) {
                        row.proxy = mode;
                    }
                    winui::text(
                        &painter,
                        o.x + 16.0,
                        o.y + 298.0,
                        t("Proxy URL"),
                        LIGHT_TEXT(),
                    );
                    winui::edit_light(
                        ui,
                        r(o, 198.0, 281.0, 388.0, 24.0),
                        &mut row.address,
                        row.proxy == 3,
                        false,
                    );
                    let hint = self.error.unwrap_or(mark(
                        "Blank fields use defaults. Relative folders use the Downloads folder.",
                    ));
                    winui::text(&painter, o.x + 16.0, o.y + 331.0, t(hint), LIGHT_TEXT());
                }
                let ok = winui::button_light(
                    ui,
                    r(o, 424.0, 348.0, 76.0, 24.0),
                    "OK",
                    ButtonKind::Default,
                    false,
                )
                .clicked();
                let cancel = winui::button_light(
                    ui,
                    r(o, 510.0, 348.0, 76.0, 24.0),
                    "Cancel",
                    ButtonKind::Normal,
                    false,
                )
                .clicked();
                if cancel || winui::escape_pressed(ui) {
                    return Outcome::Closed;
                }
                if ok {
                    match self.validate(connection_limit) {
                        Ok(profiles) => return Outcome::Done(profiles),
                        Err((index, error)) => {
                            self.selected = index;
                            self.error = Some(error);
                        }
                    }
                }
                Outcome::Open
            },
        )
    }
}
