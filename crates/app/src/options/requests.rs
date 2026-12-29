//! Shared site and stopped-download editor, adapted from requestedit.rs
//! (Mister Download Manager 1783656, GPL-3.0-or-later).
use crate::dialogs::{Outcome, question};
use crate::winui::{self, ButtonKind, LIGHT_BG, LIGHT_TEXT, r};
use sdl_engine::siterules::{SiteRule, headers_text, parse_headers};

#[derive(Default)]
struct Row {
    site: String,
    agent: String,
    headers: String,
    count: String,
    proxy: usize,
    address: String,
}
impl From<&SiteRule> for Row {
    fn from(rule: &SiteRule) -> Self {
        Self {
            site: rule.site.clone(),
            agent: rule.user_agent.clone(),
            headers: headers_text(&rule.headers),
            count: rule.connections.map(|n| n.to_string()).unwrap_or_default(),
            proxy: match rule.proxy.as_deref() {
                None => 0,
                Some("") => 1,
                _ => 2,
            },
            address: rule.proxy.clone().unwrap_or_default(),
        }
    }
}
impl Row {
    fn read(&self, sites: bool, limit: u32) -> Result<SiteRule, String> {
        let site = self.site.trim().to_ascii_lowercase();
        if sites && site.is_empty() {
            return Err("Enter a site pattern.".into());
        }
        let count = self.count.trim();
        let connections = if count.is_empty() {
            None
        } else {
            Some(
                count
                    .parse::<u32>()
                    .ok()
                    .filter(|n| (1..=limit).contains(n))
                    .ok_or_else(|| format!("Enter 1 to {limit} connections."))?,
            )
        };
        let proxy = match self.proxy {
            0 => None,
            1 => Some(String::new()),
            _ if self.address.trim().is_empty() => return Err("Enter a proxy address.".into()),
            _ => Some(self.address.trim().to_owned()),
        };
        let rule = SiteRule {
            site,
            user_agent: self.agent.trim().to_owned(),
            connections,
            proxy,
            headers: parse_headers(&self.headers)
                .map_err(|e| format!("Check request headers ({e:?})"))?,
        };
        rule.validate()?;
        Ok(rule)
    }
}
pub(crate) struct Edit {
    rows: Vec<Row>,
    selected: usize,
    id: Option<u64>,
    error: Option<String>,
}
impl Edit {
    pub(crate) fn sites(rules: &[SiteRule]) -> Self {
        Self {
            rows: rules.iter().map(Row::from).collect(),
            selected: 0,
            id: None,
            error: None,
        }
    }
    pub(crate) fn download(id: u64, rule: Option<&SiteRule>) -> Self {
        Self {
            rows: vec![rule.map(Row::from).unwrap_or_default()],
            selected: 0,
            id: Some(id),
            error: None,
        }
    }
    pub(crate) fn show(&mut self, ctx: &egui::Context, limit: u32) -> Outcome<Vec<SiteRule>> {
        let sites = self.id.is_none();
        let key = self
            .id
            .map_or_else(|| "site-rules".into(), |id| format!("connection-{id}"));
        question(
            ctx,
            &key,
            if sites {
                "Site rules"
            } else {
                "Download connection"
            },
            [602., 450.],
            false,
            LIGHT_BG(),
            |ui, o| {
                let p = ui.painter().clone();
                let label = |y: f32, s: &str| winui::text(&p, o.x + 16., o.y + y, s, LIGHT_TEXT());
                if sites {
                    let names: Vec<_> = self
                        .rows
                        .iter()
                        .map(|r| {
                            if r.site.is_empty() {
                                "New rule"
                            } else {
                                r.site.as_str()
                            }
                        })
                        .collect();
                    if !names.is_empty()
                        && let Some(i) = winui::combo_light(
                            ui,
                            r(o, 16., 12., 270., 24.),
                            &names,
                            self.selected,
                            true,
                            "site-rule-list",
                        )
                    {
                        self.selected = i;
                        self.error = None;
                    }
                    for (i, title) in ["Add", "Delete", "Up", "Down"].iter().enumerate() {
                        let j = self.selected;
                        let enabled = match i {
                            0 => true,
                            1 => !self.rows.is_empty(),
                            2 => j > 0,
                            _ => j + 1 < self.rows.len(),
                        };
                        if winui::button_light(
                            ui,
                            r(o, 294. + 74. * i as f32, 12., 70., 24.),
                            title,
                            if enabled {
                                ButtonKind::Normal
                            } else {
                                ButtonKind::Disabled
                            },
                            false,
                        )
                        .clicked()
                            && enabled
                        {
                            self.error = None;
                            match i {
                                0 => {
                                    self.selected = self.rows.len();
                                    self.rows.push(Row::default());
                                }
                                1 => {
                                    self.rows.remove(j);
                                    self.selected = j.min(self.rows.len().saturating_sub(1));
                                }
                                _ => {
                                    self.selected = if i == 2 { j - 1 } else { j + 1 };
                                    self.rows.swap(j, self.selected);
                                }
                            }
                        }
                    }
                    label(
                        58.,
                        "First match per field wins. Examples: *.example.org, https://files.example.org:8443",
                    );
                } else {
                    label(36., "Blank fields inherit site rules and global settings.");
                    label(68., "Changing the download origin clears these overrides.");
                }
                if let Some(row) = self.rows.get_mut(self.selected) {
                    if sites {
                        label(88., "Site pattern");
                        winui::edit_light(
                            ui,
                            r(o, 180., 71., 406., 24.),
                            &mut row.site,
                            true,
                            false,
                        );
                    }
                    label(121., "User-Agent");
                    winui::edit_light(ui, r(o, 180., 104., 406., 24.), &mut row.agent, true, false);
                    label(154., "Max. connections");
                    winui::edit_light(ui, r(o, 180., 137., 100., 24.), &mut row.count, true, false);
                    label(187., "Proxy");
                    if let Some(i) = winui::combo_light(
                        ui,
                        r(o, 180., 170., 130., 24.),
                        &["Inherit", "Direct", "Manual"],
                        row.proxy,
                        true,
                        "rule-proxy",
                    ) {
                        row.proxy = i;
                    }
                    winui::edit_light(
                        ui,
                        r(o, 318., 170., 268., 24.),
                        &mut row.address,
                        row.proxy == 2,
                        false,
                    );
                    label(220., "Request headers (one Name: value per line)");
                    winui::multiline_light(
                        ui,
                        r(o, 16., 230., 570., 108.),
                        &mut row.headers,
                        "rule-headers",
                        true,
                    );
                    label(
                        360.,
                        "Saved as plain text. Keep secrets out. Use Sites Logins for authentication.",
                    );
                }
                if let Some(error) = &self.error {
                    label(391., error);
                }
                if winui::button_light(
                    ui,
                    r(o, 510., 410., 76., 24.),
                    "Cancel",
                    ButtonKind::Normal,
                    false,
                )
                .clicked()
                    || winui::escape_pressed(ui)
                {
                    return Outcome::Closed;
                }
                if winui::button_light(
                    ui,
                    r(o, 424., 410., 76., 24.),
                    "OK",
                    ButtonKind::Default,
                    false,
                )
                .clicked()
                {
                    let mut rules = Vec::new();
                    for (i, row) in self.rows.iter().enumerate() {
                        match row.read(sites, limit) {
                            Ok(r) => rules.push(r),
                            Err(e) => {
                                self.selected = i;
                                self.error = Some(e);
                                return Outcome::Open;
                            }
                        }
                    }
                    return Outcome::Done(rules);
                }
                Outcome::Open
            },
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn site_rule_editor_round_trip() {
        let mut row = Row {
            site: "https://*.example.com:8080".into(),
            agent: "Agent".into(),
            headers: "X-Test: one".into(),
            count: "3".into(),
            proxy: 2,
            address: "localhost:3128".into(),
        };
        let rule = row.read(true, 4).unwrap();
        assert_eq!(Row::from(&rule).read(true, 4).unwrap(), rule);
        assert!(row.read(true, 2).is_err());
        row.headers = "Range: bytes=1-".into();
        assert!(row.read(true, 4).is_err());
        row.headers = "Cookie: secret".into();
        assert!(row.read(true, 4).is_err());
        assert_eq!(Row::default().read(false, 4).unwrap(), SiteRule::default());
    }
}
