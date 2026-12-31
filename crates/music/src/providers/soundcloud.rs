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

fn flat_track(r: &Value) -> Option<Candidate> {
    let link = super::live::checked_link(
        r["webpage_url"]
            .as_str()
            .or_else(|| r["permalink_url"].as_str())?,
        "soundcloud.com",
    )?;
    if r["access"] == "preview"
        || r["availability"] == "premium_only"
        || r["media"]["transcodings"][0]["url"]
            .as_str()
            .is_some_and(|u| u.contains("/preview/"))
    {
        return None;
    }
    let mut row = if r["full_duration"].is_number() {
        parse(r)?
    } else {
        let author = r["uploader"].as_str()?;
        let mut row = Candidate::new(
            NAME,
            id(&r["id"])?,
            r["title"].as_str()?,
            author,
            r["duration"].as_f64()?,
        )?;
        row.artists.push(author.into());
        row.views = count(&r["view_count"]);
        row.explicit = Some(false);
        row.album = string(&r["album"]);
        row.verified = r["channel_is_verified"] == true;
        row
    };
    row.link = Some(link.into());
    Some(row)
}
pub(super) async fn search(
    backend: &dyn super::SearchBackend,
    q: &str,
) -> crate::Result<Vec<Candidate>> {
    let title = q.split_once('-').map_or(q, |(_, title)| title);
    let short = title.split('(').next().unwrap_or_default().trim();
    let mut rows = vec![];
    let mut seen = std::collections::HashSet::new();
    let mut error = None;
    for query in std::iter::once(q).chain((!short.is_empty() && short != q).then_some(short)) {
        let page = match backend.flat(format!("scsearch20:{query}")).await {
            Ok(page) => page,
            Err(e) => {
                error = Some(e);
                continue;
            }
        };
        let items = page["entries"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("Missing SoundCloud entries"))?;
        rows.extend(
            items
                .iter()
                .take(20)
                .filter_map(flat_track)
                .filter(|r| seen.insert(r.result_id.clone())),
        );
    }
    if rows.is_empty()
        && let Some(error) = error
    {
        return Err(error);
    }
    Ok(rows)
}
