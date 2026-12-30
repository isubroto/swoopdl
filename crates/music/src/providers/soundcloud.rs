pub const NAME: &str = "soundcloud";

use super::{Candidate, count, id, string};
use serde_json::Value;
pub fn parse(r: &Value) -> Option<Candidate> {
    if r.get("kind").is_some_and(|v| v != "track")
        || r["media"]["transcodings"][0]["url"]
            .as_str()
            .is_some_and(|u| u.contains("/preview/"))
    {
        return None;
    }
    let author = r["user"]["username"].as_str()?;
    let mut entry = Candidate::new(
        NAME,
        id(&r["id"])?,
        r["title"].as_str()?,
        author,
        r["full_duration"].as_f64()? / 1000.0,
    )?;
    entry.artists.push(author.to_owned());
    entry.verified = r["user"]["verified"] == true;
    entry.explicit = Some(false);
    entry.album =
        string(&r["album_name"]).or_else(|| string(&r["publisher_metadata"]["album_title"]));
    entry.views = count(&r["playback_count"]);
    Some(entry)
}
