//! Persistent totals for completed downloads.

use std::borrow::Cow;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::dialogs::{self, Outcome};
use crate::i18n::t;
use crate::model::{self, Category, Item, Status};

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
pub struct Totals {
    pub count: u64,
    pub bytes: u64,
}

impl Totals {
    fn add(&mut self, bytes: u64) {
        self.count = self.count.saturating_add(1);
        self.bytes = self.bytes.saturating_add(bytes);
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
}

impl Statistics {
    pub fn record(&mut self, item: &Item, day: chrono::NaiveDate) {
        if item.context.private || item.status != Status::Complete {
            return;
        }
        let bytes = item.downloaded;
        self.by_day.entry(day.to_string()).or_default().add(bytes);
        self.by_host
            .entry(item.url.host_str().unwrap_or_default().to_owned())
            .or_default()
            .add(bytes);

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
        row.totals.add(bytes);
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
    pub fn show(&mut self, ctx: &egui::Context, stats: &Statistics) -> Outcome<()> {
        const SIZE: [f32; 2] = [560.0, 390.0];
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
                        .max_rect(crate::winui::r(origin, 14.0, 14.0, 532.0, 362.0)),
                    |ui| {
                        if stats.by_day.is_empty() {
                            ui.label(t("No completed downloads recorded yet."));
                        } else {
                            ui.horizontal(|ui| {
                                ui.selectable_value(self, Self::Day, t("By day"));
                                ui.selectable_value(self, Self::Host, t("By host"));
                                ui.selectable_value(self, Self::Category, t("By category"));
                            });
                            ui.add_space(8.0);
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

        let (heading, rows): (&str, Vec<(Cow<'_, str>, Totals)>) = match self {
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

        let row_height = ui.text_style_height(&egui::TextStyle::Body) + 8.0;
        TableBuilder::new(ui)
            .id_salt(heading)
            .striped(true)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::remainder().at_least(120.0).clip(true))
            .column(Column::exact(130.0).clip(true))
            .column(Column::exact(140.0).clip(true))
            .max_scroll_height(300.0)
            .header(row_height, |mut header| {
                for title in [heading, t("Completed downloads"), t("Total size")] {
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
                        ui.label(model::size(totals.bytes))
                            .on_hover_text(totals.bytes.to_string());
                    });
                })
            });
    }
}
