pub const NAME: &str = "bandcamp";

use super::{Candidate, string};
use serde_json::Value;
pub fn parse(r: &Value) -> Option<Candidate> {
    let author = r["band"]["name"]
        .as_str()
        .or_else(|| r["artist_title"].as_str())?;
    let url = r["bandcamp_url"]
        .as_str()
        .or_else(|| r["track_url"].as_str())?;
    let title = r["title"].as_str().or_else(|| r["track_title"].as_str())?;
    let length = r["tracks"][0]["duration"]
        .as_f64()
        .or_else(|| r["track_duration_seconds"].as_f64())?;
    let mut entry = Candidate::new(NAME, url.to_owned(), title, author, length)?;
    entry.artists = author.split(", ").map(str::to_owned).collect();
    entry.album = string(&r["album_title"]);
    Some(entry)
}
