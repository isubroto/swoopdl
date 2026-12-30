use std::time::Duration;

pub const NAME: &str = "synced";

/// Accept a supplied LRC document or a JSON record containing synchronized text.
pub fn extract(input: &str) -> Option<String> {
    let input = input.trim_start_matches('\u{feff}').trim();
    let text = if input.starts_with('{') {
        let record: serde_json::Value = serde_json::from_str(input).ok()?;
        record["syncedLyrics"].as_str()?.to_owned()
    } else {
        input.to_owned()
    };
    text.lines()
        .any(|line| {
            let Some((time, _)) = line.strip_prefix('[').and_then(|s| s.split_once(']')) else {
                return false;
            };
            let Some((minutes, seconds)) = time.split_once(':') else {
                return false;
            };
            let (seconds, fraction) = seconds.split_once('.').unwrap_or((seconds, "0"));
            minutes.parse::<u32>().is_ok()
                && seconds.parse::<u32>().is_ok_and(|s| s < 60)
                && (1..=3).contains(&fraction.len())
                && fraction.bytes().all(|b| b.is_ascii_digit())
        })
        .then(|| text.trim().replace("\r\n", "\n"))
}

/// Render supplied lines in their original order.
pub fn render(lines: &[(Duration, &str)]) -> String {
    lines
        .iter()
        .map(|(at, text)| crate::lrc::line(*at, text))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn write(path: &std::path::Path, lyrics: &str) -> crate::Result<()> {
    crate::pipeline::publish(path, |out| {
        writeln!(out, "{lyrics}")?;
        Ok(())
    })
}
