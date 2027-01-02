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
    options
        .output
        .split(['/', '\\'])
        .map(|part| component(song, options, part))
        .collect::<Vec<_>>()
        .join("/")
}

pub(crate) fn search_query(song: &Song, template: &str) -> crate::Result<String> {
    anyhow::ensure!(
        !template.contains("{output-ext}"),
        "No output extension in a search query"
    );
    let (query, expanded) = expand(song, None, template);
    if expanded {
        Ok(query)
    } else {
        Ok(format!(
            "{} - {}{template}",
            song.artists.first().map_or("", String::as_str),
            song.name
        ))
    }
}

fn expand(song: &Song, format: Option<&str>, template: &str) -> (String, bool) {
    let field = |key: &str| match song.fields.get(key) {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(serde_json::Value::Number(n)) => n.to_string(),
        _ => String::new(),
    };
    let mut output = String::new();
    let mut expanded = false;
    for part in template.split_inclusive('}') {
        let Some((prefix, key)) = part.strip_suffix('}').and_then(|s| s.rsplit_once('{')) else {
            output.push_str(part);
            continue;
        };
        let value = match key {
            "artists" if format.is_some() => song.artists.join(", "),
            "artist" | "artists" => song.artists.first().cloned().unwrap_or_default(),
            "title" => song.name.clone(),
            "output-ext" => format.unwrap_or_default().into(),
            "track-id" => crate::catalog::track_id(&song.url)
                .unwrap_or_default()
                .into(),
            "album" => field("album_name"),
            "track-number" => field("track_number")
                .parse::<u32>()
                .ok()
                .filter(|n| *n > 0)
                .map(|n| format!("{n:02}"))
                .unwrap_or_default(),
            "list-position" => {
                let pos = field("list_position");
                if pos.is_empty() {
                    pos
                } else {
                    format!("{pos:0>width$}", width = field("list_length").len())
                }
            }
            "original-date" => field("date"),
            "genre" => song
                .fields
                .get("genres")
                .and_then(|v| v[0].as_str())
                .unwrap_or_default()
                .into(),
            "album-artist" | "disc-number" | "disc-count" | "duration" | "year"
            | "tracks-count" | "isrc" | "publisher" | "list-length" | "list-name" => {
                field(&key.replace('-', "_"))
            }
            _ => {
                output.push_str(part);
                continue;
            }
        };
        expanded = true;
        output.push_str(prefix);
        output.push_str(&value);
    }
    (output, expanded)
}

fn component(song: &Song, options: &Options, template: &str) -> String {
    let (output, _) = expand(song, Some(&options.format), template);
    let mut output = sanitize(&output);
    // spotDL trims leading dots from the assembled component, including the extension.
    if output.starts_with('.') && output != ".spotdl" {
        output = output.trim_start_matches('.').to_owned();
    }
    if options.ascii {
        output = sanitize(&deunicode::deunicode(&output));
    }
    if options.restrict {
        output = deunicode::deunicode(&output)
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
    }
    // Keep the extension when truncating multi-byte titles for common filesystem limits.
    let suffix = format!(".{}", options.format);
    let limit = options.max_filename_length.min(255);
    if output.len() > limit && suffix.len() < limit && output.ends_with(&suffix) {
        output.truncate(output.floor_char_boundary(limit - suffix.len()));
        output.push_str(&suffix);
    }
    output.truncate(output.floor_char_boundary(limit));
    let mut output = output.trim_end_matches([' ', '.']).to_owned();
    if cfg!(windows) && windows_device(&output) {
        // Device names start with ASCII. Replace one byte only at the length limit.
        let replaced = usize::from(output.len() == limit);
        output.replace_range(..replaced, "_");
    }
    output
}

fn windows_device(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

pub fn slugify(value: &str) -> String {
    let romanized;
    let value = if value.chars().any(
        |c| matches!(c,'\u{3000}'..='\u{30ff}'|'\u{3400}'..='\u{9faf}'|'\u{ff00}'..='\u{ff9f}'),
    ) {
        romanized = kakasi::convert(value).romaji;
        &romanized
    } else {
        value
    };
    let ascii = deunicode::deunicode(value);
    let bytes = ascii.as_bytes();
    let mut out = String::new();
    let mut separator = false;
    for (i, &c) in bytes.iter().enumerate() {
        if c == b'\''
            || (c == b','
                && i > 0
                && bytes[i - 1].is_ascii_digit()
                && bytes.get(i + 1).is_some_and(u8::is_ascii_digit))
        {
            continue;
        }
        if c.is_ascii_alphanumeric() || matches!(c, b'!' | b'@' | b'$') {
            if separator && !out.is_empty() {
                out.push('-');
            }
            separator = false;
            out.push(c.to_ascii_lowercase() as char);
        } else {
            separator = true;
        }
    }
    out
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
