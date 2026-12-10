use egui::{Color32, FontId, Pos2, Rect, Stroke};

use super::history::{HISTORY_SECONDS, SpeedHistory};
use crate::i18n::{mark, t};
use crate::model::{self, Item, Status};
use crate::winui::{self, r};

fn plot_height() -> f32 {
    crate::theme::metrics().speed_plot_height.clamp(24.0, 160.0)
}

pub(super) fn header_height(chart: bool) -> f32 {
    if chart { 128.0 + plot_height() } else { 82.0 }
}

pub(super) fn paint_header(
    ui: &egui::Ui,
    o: Pos2,
    width: f32,
    item: &Item,
    compact: bool,
    timeline: Option<(&SpeedHistory, f64)>,
) {
    let p = ui.painter();
    let c = crate::theme::colors();
    let has_chart = timeline.is_some();
    if !compact {
        let panel = r(o, 17.0, 12.0, width - 34.0, header_height(has_chart) - 22.0);
        let radius = crate::theme::metrics().speed_radius;
        p.rect_filled(
            panel,
            radius,
            c.component_color("speed.panel", c.egui_widget),
        );
        p.rect_stroke(
            panel,
            radius,
            Stroke::new(1.0, c.component_color("speed.border", c.list_frame)),
            egui::StrokeKind::Inside,
        );
    }

    let speed = if item.status == Status::Downloading {
        model::rate(item.rate())
    } else {
        String::new()
    };
    let eta = item.time_left();
    let (speed_x, eta_x, eta_right, label_y, value_y, value_size) = if !compact {
        (
            32.0,
            242.0,
            width - 151.0,
            34.0,
            63.0,
            crate::theme::metrics().speed_value_size.clamp(12.0, 30.0),
        )
    } else {
        (17.0, 159.0, width - 145.0, 23.0, 45.0, 17.0)
    };
    for (x, right, label, value) in [
        (speed_x, eta_x - 10.0, mark("Transfer rate"), speed),
        (eta_x, eta_right, mark("Time left"), eta),
    ] {
        display(
            ui,
            o,
            x..right,
            label_y,
            12.0,
            t(label),
            c.component_color("speed.muted", c.muted),
        );
        let value = if value.is_empty() { "—" } else { &value };
        display(
            ui,
            o,
            x..right,
            value_y,
            value_size,
            value,
            c.component_color("speed.text", winui::TEXT()),
        );
    }

    if let Some((history, now)) = timeline {
        timeline_chart(ui, o, width, history, now);
    }
}

fn timeline_chart(ui: &egui::Ui, o: Pos2, width: f32, history: &SpeedHistory, now: f64) {
    let p = ui.painter();
    let c = crate::theme::colors();
    let height = plot_height();
    let plot = r(o, 32.0, 92.0, width - 64.0, height);
    let text = c.component_color("speed.text", winui::TEXT());
    let muted = c.component_color("speed.muted", c.muted);
    let grid = c.component_color("speed.grid", c.list_frame);
    let heading = t(mark("Speed history"));
    display(ui, o, 32.0..227.0, 84.0, 12.0, heading, text);
    let peak = history
        .samples
        .iter()
        .map(|&(_, rate)| rate)
        .reduce(f64::max);
    let peak_caption = peak
        .map(|rate| crate::i18n::fmt(t(mark("Peak {speed}")), &[("speed", &model::rate(rate))]));
    if let Some(caption) = &peak_caption {
        display(ui, o, 242.0..width - 32.0, 84.0, 12.0, caption, muted);
    }
    display(
        ui,
        o,
        32.0..227.0,
        109.0 + height,
        11.0,
        t(mark("60 seconds ago")),
        muted,
    );
    let now_label = t(mark("Now"));
    let now_x = (width - 32.0 - winui::text_width_font(p, FontId::proportional(11.0), now_label))
        .max(width / 2.0);
    display(
        ui,
        o,
        now_x..width - 31.0,
        109.0 + height,
        11.0,
        now_label,
        muted,
    );

    let chart = ui.interact(
        plot,
        egui::Id::unique("progress-speed-history"),
        egui::Sense::hover(),
    );
    let accessible_label = t(mark("Speed over the last 60 seconds"));
    let description = match &peak_caption {
        Some(peak) => format!("{accessible_label}. {peak}"),
        None => accessible_label.to_owned(),
    };
    winui::expose(&chart, egui::Role::Image, &description, true, None);

    p.rect_filled(
        plot,
        crate::theme::metrics().speed_plot_radius,
        c.component_color("speed.plot", c.egui_panel),
    );
    for fraction in [0.0, 0.25, 0.5, 0.75, 1.0] {
        let x = egui::lerp(plot.x_range(), fraction);
        p.line_segment(
            [egui::pos2(x, plot.top()), egui::pos2(x, plot.bottom())],
            Stroke::new(1.0, grid),
        );
    }
    for fraction in [0.0, 0.5, 1.0] {
        let y = egui::lerp(plot.y_range(), fraction);
        p.line_segment(
            [egui::pos2(plot.left(), y), egui::pos2(plot.right(), y)],
            Stroke::new(1.0, grid),
        );
    }
    let Some(peak) = peak else {
        let caption = t(mark("No speed readings yet"));
        display(
            ui,
            o,
            42.0..width - 42.0,
            97.0 + height / 2.0,
            12.0,
            caption,
            muted,
        );
        return;
    };
    let accent = c.component_color("speed.trace", c.accent);
    let trace = Stroke::new(
        crate::theme::metrics().speed_trace_width.clamp(0.5, 6.0),
        accent,
    );
    let p = p.with_clip_rect(plot);
    let inner = plot.shrink(2.0);
    let point = |at, rate| {
        let age = ((now - at) / HISTORY_SECONDS) as f32;
        let x = if winui::rtl() { age } else { 1.0 - age };
        let height = if peak > 0.0 {
            (rate / peak) as f32
        } else {
            0.0
        };
        egui::pos2(
            egui::lerp(inner.x_range(), x),
            egui::lerp(inner.y_range(), 1.0 - height),
        )
    };
    let mut previous = None;
    for &(at, speed) in &history.samples {
        let current = point(at, speed);
        if let Some((last_at, last_point)) = previous
            && at - last_at <= 2.0
        {
            p.line_segment([last_point, current], trace);
        } else {
            p.circle_filled(current, 1.5, accent);
        }
        previous = Some((at, current));
    }
    if let Some((_, latest)) = previous {
        p.circle_filled(latest, 2.5, accent);
    }
}

fn display(
    ui: &egui::Ui,
    o: Pos2,
    x: std::ops::Range<f32>,
    y: f32,
    size: f32,
    label: &str,
    color: Color32,
) {
    let p = ui.painter();
    let font = FontId::proportional(size);
    let shown = winui::ellipsize(p, &font, label, x.end - x.start);
    let rc: Rect = winui::text_font(p, font, o.x + x.start, o.y + y, &shown, color);
    if shown != label {
        winui::full_on_hover(
            ui,
            rc,
            ("progress-summary", x.start as i32, y as i32),
            label,
        );
    }
}
