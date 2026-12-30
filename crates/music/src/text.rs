use crate::{Options, Song};

pub fn sanitize(value: &str) -> String {
    value
        .replace(['/', '?', '\\', '*', '|', '<', '>'], "")
        .replace('"', "'")
        .replace(':', "-")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn filename(song: &Song, options: &Options) -> String {
    let mut output = String::new();
    for part in options.output.split_inclusive('}') {
        match part.rsplit_once('{') {
            Some((prefix, key @ ("artists}" | "title}" | "output-ext}"))) => {
                output.push_str(prefix);
                match key {
                    "artists}" => output.push_str(&song.artists.join(", ")),
                    "title}" => output.push_str(&song.name),
                    _ => output.push_str(&options.format),
                }
            }
            _ => output.push_str(part),
        }
    }
    sanitize(&output)
}

pub fn slugify(value: &str) -> String {
    value
        .split(|c: char| !c.is_alphanumeric() && !matches!(c, '!' | '@' | '$'))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-")
        .to_lowercase()
}

/// Normalized insertion/deletion similarity on Unicode scalar values.
pub fn ratio(left: &str, right: &str) -> f64 {
    let right: Vec<_> = right.chars().collect();
    let total = left.chars().count() + right.len();
    if total == 0 {
        return 100.0;
    }
    let mut lengths = vec![0usize; right.len() + 1];
    for a in left.chars() {
        let mut diagonal = 0;
        for (i, b) in right.iter().enumerate() {
            let previous = lengths[i + 1];
            lengths[i + 1] = if a == *b {
                diagonal + 1
            } else {
                previous.max(lengths[i])
            };
            diagonal = previous;
        }
    }
    200.0 * lengths[right.len()] as f64 / total as f64
}
