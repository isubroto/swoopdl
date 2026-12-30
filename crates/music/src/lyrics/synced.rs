use std::time::Duration;

/// Render supplied lines in their original order.
pub fn render(lines: &[(Duration, &str)]) -> String {
    lines
        .iter()
        .map(|(at, text)| crate::lrc::line(*at, text))
        .collect::<Vec<_>>()
        .join("\n")
}
