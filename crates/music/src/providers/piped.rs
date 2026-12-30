pub const NAME: &str = "piped";

use super::{Candidate, count};
use serde_json::Value;
pub fn parse(r: &Value, music_songs: bool) -> Option<Candidate> {
    if r["type"] != "stream" {
        return None;
    }
    let base = url::Url::parse("https://example.invalid/").ok()?;
    let url = base.join(r["url"].as_str()?).ok()?;
    let id = url.query_pairs().find(|(k, _)| k == "v")?.1.into_owned();
    let author = r["uploaderName"].as_str()?;
    let mut entry = Candidate::new(
        NAME,
        id,
        r["title"].as_str()?,
        author,
        r["duration"].as_f64()?,
    )?;
    entry.views = count(&r["views"]);
    entry.verified = music_songs;
    if music_songs {
        entry.artists.push(author.to_owned());
    }
    Some(entry)
}
