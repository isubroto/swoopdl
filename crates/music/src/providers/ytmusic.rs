pub const NAME: &str = "youtube-music";

use super::{Candidate, duration, id, string};
use serde_json::Value;
pub fn parse(r: &Value) -> Option<Candidate> {
    let artists: Vec<_> = r["artists"]
        .as_array()?
        .iter()
        .filter_map(|a| a["name"].as_str())
        .filter(|s| !s.trim().is_empty() && !view_count(s))
        .map(str::to_owned)
        .collect();
    let mut entry = Candidate::new(
        NAME,
        id(&r["videoId"])?,
        r["title"].as_str()?,
        artists.first()?,
        duration(&r["duration"])
            .or_else(|| r["duration_seconds"].as_f64())
            .unwrap_or_default(),
    )?;
    entry.artists = artists;
    entry.views = super::count(&r["views"]).or_else(|| super::count(&r["view_count"]));
    entry.album = string(&r["album"]["name"]);
    entry.explicit = r["isExplicit"].as_bool();
    entry.verified = r["resultType"] == "song";
    Some(entry)
}
fn view_count(name: &str) -> bool {
    let tokens = name
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    if !matches!(
        tokens.last().map(String::as_str),
        Some("wiedergabe" | "wiedergaben")
    ) {
        return false;
    }
    let numeric = &tokens[0];
    (tokens.len() == 2
        || (tokens.len() == 3 && matches!(tokens[1].as_str(), "tsd." | "mio." | "mrd.")))
        && numeric.starts_with(|c: char| c.is_ascii_digit())
        && numeric
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, ',' | '.'))
}
