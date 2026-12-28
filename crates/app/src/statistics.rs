//! Local download statistics. Outcome accounting, failure groups and timed rates
//! adapted from upstream stats.rs and statswin.rs (#2434, 06d7ec44), GPL-3.0-or-later.

use std::borrow::Cow;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::dialogs::{self, Outcome};
use crate::i18n::t;
use crate::model::{self, Category, Item, Status};

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Totals {
    pub count: u64,
    pub bytes: u64,
    pub failed: u64,
    pub removed: u64,
    timed_bytes: u64,
    active_ms: u64,
}

#[derive(Clone, Copy)]
enum Event {
    Finished { bytes: u64, timed: u64, ms: u64 },
    Failed,
    Removed,
}

fn reason_of(failure: Option<&sdl_engine::Error>) -> String {
    use sdl_engine::Error as E;
    match failure {
        Some(E::Status(code)) => format!("HTTP {}", code.as_u16()),
        Some(E::Throttled(..) | E::BotCheck | E::GotWebPage) => "Site".into(),
        Some(E::Http(_) | E::Adapter(_) | E::Net { .. }) => "Network".into(),
        Some(E::FileChanged | E::BadRange(_) | E::NoRanges | E::ShortBody) => {
            "Changed or incomplete file".into()
        }
        Some(
            E::Io(_)
            | E::NoSpace { .. }
            | E::DiskFull
            | E::TooBigForDrive { .. }
            | E::InUse(_)
            | E::DestinationUnavailable(_)
            | E::DriveGone
            | E::PathTooLong(_),
        ) => "Disk".into(),
        _ => "Other".into(),
    }
}

impl Totals {
    fn add(&mut self, event: Event) {
        match event {
            Event::Finished { bytes, timed, ms } => {
                self.count = self.count.saturating_add(1);
                self.bytes = self.bytes.saturating_add(bytes);
                if ms > 0 && timed > 0 {
                    self.timed_bytes = self.timed_bytes.saturating_add(timed);
                    self.active_ms = self.active_ms.saturating_add(ms);
                }
            }
            Event::Failed => self.failed = self.failed.saturating_add(1),
            Event::Removed => self.removed = self.removed.saturating_add(1),
        }
    }

    pub fn speed(self) -> Option<f64> {
        (self.active_ms > 0).then(|| self.timed_bytes as f64 * 1000.0 / self.active_ms as f64)
    }

    fn reliability(self) -> Option<f64> {
        let total = self.count as f64 + self.failed as f64 + self.removed as f64;
        (total > 0.0).then(|| self.count as f64 / total)
    }
}

#[derive(Deserialize, Serialize)]
pub struct CategoryTotals {
    pub category: Category,
    /// The name at completion. The category editor can reuse a deleted custom ID.
    custom_name: Option<String>,
    pub totals: Totals,
}

#[derive(Default, Deserialize, Serialize)]
pub struct Statistics {
    pub by_day: BTreeMap<String, Totals>,
    pub by_host: BTreeMap<String, Totals>,
    pub by_category: Vec<CategoryTotals>,
    #[serde(default)]
    reasons: BTreeMap<String, u64>,
    #[serde(default)]
    disabled: bool,
    #[serde(skip)]
    confirming_reset: bool,
}

impl Statistics {
    fn overall(&self) -> Totals {
        let mut all = Totals::default();
        for day in self.by_day.values() {
            all.count = all.count.saturating_add(day.count);
            all.bytes = all.bytes.saturating_add(day.bytes);
            all.failed = all.failed.saturating_add(day.failed);
            all.removed = all.removed.saturating_add(day.removed);
            all.timed_bytes = all.timed_bytes.saturating_add(day.timed_bytes);
            all.active_ms = all.active_ms.saturating_add(day.active_ms);
        }
        all
    }

    #[cfg(test)]
    pub fn record(&mut self, item: &Item, day: chrono::NaiveDate) {
        self.ended(item, day, 0, 0);
    }

    pub fn ended(&mut self, item: &Item, day: chrono::NaiveDate, initial: u64, ms: u64) {
        match item.status {
            Status::Complete => self.add(
                item,
                day,
                Event::Finished {
                    bytes: item.downloaded,
                    timed: item.downloaded.saturating_sub(initial),
                    ms,
                },
            ),
            Status::Error => self.failed(
                item,
                day,
                item.snap.as_ref().and_then(|s| s.failure.as_ref()),
            ),
            _ => {}
        }
    }

    pub fn failed(
        &mut self,
        item: &Item,
        day: chrono::NaiveDate,
        error: Option<&sdl_engine::Error>,
    ) {
        if self.disabled || item.context.private {
            return;
        }
        let n = self.reasons.entry(reason_of(error)).or_default();
        *n = n.saturating_add(1);
        self.add(item, day, Event::Failed);
    }

    pub fn removed(&mut self, item: &Item, day: chrono::NaiveDate) {
        if item.status != Status::Complete {
            self.add(item, day, Event::Removed);
        }
    }

    pub fn cancel_reset(&mut self) {
        self.confirming_reset = false;
    }

    fn reset(&mut self) {
        *self = Self {
            disabled: self.disabled,
            ..Default::default()
        };
    }

    fn add(&mut self, item: &Item, day: chrono::NaiveDate, event: Event) {
        if self.disabled || item.context.private {
            return;
        }
        self.by_day.entry(day.to_string()).or_default().add(event);
        self.by_host
            .entry(item.url.host_str().unwrap_or_default().to_owned())
            .or_default()
            .add(event);

        let category = item.category;
        let custom_name = match category {
            Category::Custom(id) => model::custom(id).map(|custom| custom.name),
            _ => None,
        };
        let index = self
            .by_category
            .iter()
            .position(|row| row.category == category && row.custom_name == custom_name);
        let row = match index {
            Some(index) => &mut self.by_category[index],
            None => {
                self.by_category.push(CategoryTotals {
                    category,
                    custom_name,
                    totals: Totals::default(),
                });
                self.by_category.last_mut().expect("category just added")
            }
        };
        row.totals.add(event);
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub enum Group {
    #[default]
    Day,
    Host,
    Category,
}

impl Group {
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        stats: &mut Statistics,
        dirty: &mut bool,
    ) -> Outcome<()> {
        const SIZE: [f32; 2] = [800.0, 440.0];
        const TITLE: &str = crate::i18n::mark("Download statistics");
        dialogs::window(
            ctx,
            "download-statistics",
            TITLE,
            SIZE,
            true,
            crate::winui::BG(),
            |ui, origin| {
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(crate::winui::r(origin, 14.0, 14.0, 772.0, 412.0)),
                    |ui| {
                        ui.horizontal(|ui| {
                            let mut enabled = !stats.disabled;
                            if ui.checkbox(&mut enabled, t("Keep download statistics")).changed() {
                                stats.disabled = !enabled;
                                *dirty = true;
                            }
                            if stats.confirming_reset {
                                ui.label(t("Clear all download statistics?"));
                                if ui.button(t("Clear")).clicked() {
                                    stats.reset();
                                    *dirty = true;
                                }
                                if ui.button(t("Cancel")).clicked() {
                                    stats.confirming_reset = false;
                                }
                            } else if ui.add_enabled(!stats.by_day.is_empty(), egui::Button::new(t("Reset statistics..."))).clicked() {
                                stats.confirming_reset = true;
                            }
                        });
                        if stats.by_day.is_empty() {
                            ui.label(t("No download statistics recorded yet."));
                        } else {
                            ui.horizontal(|ui| {
                                ui.selectable_value(self, Self::Day, t("By day"));
                                ui.selectable_value(self, Self::Host, t("By host"));
                                ui.selectable_value(self, Self::Category, t("By category"));
                            });
                            ui.label(t("Reliability is the share of outcomes that finished. Each failure and unfinished removal counts."));
                            ui.label(t("Speed uses new bytes and elapsed time from successful runs. Pauses and private downloads are excluded."));
                            if !stats.reasons.is_empty() {
                                let reasons = stats.reasons.iter().map(|(key,n)| format!("{} ({n})", t(key))).collect::<Vec<_>>().join(", ");
                                ui.add(egui::Label::new(format!("{}: {reasons}", t("All failures"))).truncate()).on_hover_text(reasons);
                            }
                            self.table(ui, stats);
                        }
                        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                            Outcome::Closed
                        } else {
                            Outcome::Open
                        }
                    },
                )
                .inner
            },
        )
    }

    fn table(self, ui: &mut egui::Ui, stats: &Statistics) {
        use egui_extras::{Column, TableBuilder};

        let (heading, mut rows): (&str, Vec<(Cow<'_, str>, Totals)>) = match self {
            Self::Day => (
                t("Day"),
                stats
                    .by_day
                    .iter()
                    .rev()
                    .map(|(day, &totals)| (Cow::Borrowed(day.as_str()), totals))
                    .collect(),
            ),
            Self::Host => (
                t("Host"),
                stats
                    .by_host
                    .iter()
                    .map(|(host, &totals)| {
                        let label = if host.is_empty() { t("No host") } else { host };
                        (Cow::Borrowed(label), totals)
                    })
                    .collect(),
            ),
            Self::Category => {
                let mut rows: Vec<_> = stats
                    .by_category
                    .iter()
                    .map(|row| {
                        let label = row
                            .custom_name
                            .as_deref()
                            .map_or_else(|| Cow::Owned(row.category.shown()), Cow::Borrowed);
                        (label, row.totals)
                    })
                    .collect();
                rows.sort_by(|a, b| a.0.cmp(&b.0));
                (t("Category"), rows)
            }
        };

        rows.insert(0, (Cow::Borrowed(t("All time")), stats.overall()));
        let row_height = ui.text_style_height(&egui::TextStyle::Body) + 8.0;
        TableBuilder::new(ui)
            .id_salt(heading)
            .striped(true)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::remainder().at_least(120.0).clip(true))
            .columns(Column::exact(70.0).clip(true), 3)
            .columns(Column::exact(112.0).clip(true), 3)
            .max_scroll_height(235.0)
            .header(row_height, |mut header| {
                for title in [
                    heading,
                    t("Finished"),
                    t("Failed"),
                    t("Removed"),
                    t("Total size"),
                    t("Avg. speed"),
                    t("Reliability"),
                ] {
                    header.col(|ui| {
                        ui.add(egui::Label::new(egui::RichText::new(title).strong()).truncate());
                    });
                }
            })
            .body(|body| {
                body.rows(row_height, rows.len(), |mut row| {
                    let (label, totals) = &rows[row.index()];
                    row.col(|ui| {
                        ui.add(egui::Label::new(label.as_ref()).truncate());
                    });
                    row.col(|ui| {
                        ui.label(totals.count.to_string());
                    });
                    row.col(|ui| {
                        ui.label(totals.failed.to_string());
                    });
                    row.col(|ui| {
                        ui.label(totals.removed.to_string());
                    });
                    row.col(|ui| {
                        ui.label(model::size(totals.bytes))
                            .on_hover_text(totals.bytes.to_string());
                    });
                    row.col(|ui| {
                        ui.label(totals.speed().map_or_else(|| "—".into(), model::rate));
                    });
                    row.col(|ui| {
                        ui.label(
                            totals
                                .reliability()
                                .map_or_else(|| "—".into(), |r| crate::i18n::percent(r, 1)),
                        );
                    });
                })
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statistics_legacy_totals_privacy_and_reset() {
        let mut stats: Statistics = serde_json::from_str(
            r#"{"by_day":{"2026-01-01":{"count":1,"bytes":10}},"by_host":{},"by_category":[]}"#,
        )
        .unwrap();
        let day = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        let mut item = Item::new(
            1,
            "https://example.org/file?secret".parse().unwrap(),
            "file".into(),
            Category::Video,
        );
        assert_eq!(stats.by_day["2026-01-01"].speed(), None);
        item.context.private = true;
        item.status = Status::Error;
        stats.ended(&item, day, 0, 0);
        stats.removed(&item, day);
        assert!(stats.reasons.is_empty() && stats.by_host.is_empty());
        item.context.private = false;
        stats.failed(&item, day, Some(&sdl_engine::Error::DiskFull));
        stats.removed(&item, day);
        item.status = Status::Complete;
        item.downloaded = 6 << 30;
        stats.ended(&item, day, 4 << 30, 2000);
        item.downloaded = 1 << 30;
        stats.ended(&item, day, 0, 4000);
        let totals = stats.by_day["2026-01-01"];
        assert_eq!(totals.speed(), Some((1u64 << 29) as f64));
        assert_eq!(totals.reliability(), Some(0.6));
        stats.ended(&item, day.succ_opt().unwrap(), 0, 2000);
        assert_eq!(stats.overall().reliability(), Some(4.0 / 6.0));
        assert_eq!(stats.overall().speed(), Some((1u64 << 29) as f64));
        assert_eq!(stats.by_category[0].totals.failed, 1);
        stats.disabled = true;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("stats.json");
        std::fs::write(&file, serde_json::to_vec(&stats).unwrap()).unwrap();
        let json = std::fs::read_to_string(file).unwrap();
        assert!(!json.contains("secret"));
        let mut stats: Statistics = serde_json::from_str(&json).unwrap();
        assert_eq!(stats.reasons["Disk"], 1);
        assert_eq!(stats.by_host["example.org"].removed, 1);
        stats.reset();
        stats.ended(&item, day, 0, 1);
        stats.failed(&item, day, None);
        stats.removed(&item, day);
        assert!(
            stats.disabled
                && stats.by_day.is_empty()
                && stats.by_host.is_empty()
                && stats.by_category.is_empty()
                && stats.reasons.is_empty()
        );
    }

    #[test]
    fn statistics_counter_limits_and_unknown_time() {
        let mut totals = Totals::default();
        assert_eq!(totals.reliability(), None);
        for _ in 0..2 {
            totals.add(Event::Finished {
                bytes: u64::MAX,
                timed: u64::MAX,
                ms: 0,
            });
        }
        assert_eq!(totals.bytes, u64::MAX);
        assert_eq!(totals.speed(), None);
    }
}
