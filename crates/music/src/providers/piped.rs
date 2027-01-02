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

pub(super) async fn search(
    backend: &dyn super::SearchBackend,
    q: &str,
    filter: super::Filter,
) -> crate::Result<Vec<Candidate>> {
    let songs = filter != super::Filter::Videos;
    let request = |kind: &str| -> crate::Result<url::Url> {
        let mut url = url::Url::parse("https://api.piped.private.coffee/search")?;
        url.query_pairs_mut()
            .append_pair("q", q)
            .append_pair("filter", kind);
        Ok(url)
    };
    let page = if songs {
        backend.get(request("music_songs")?).await?
    } else {
        // Some instances serve regular videos while the music index is unavailable.
        match backend.get(request("music_videos")?).await {
            Ok(page) => page,
            Err(_) => backend.get(request("videos")?).await?,
        }
    };
    let rows = page["items"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("Missing Piped items"))?;
    Ok(rows
        .iter()
        .filter_map(|r| parse(r, songs))
        .filter(super::live::video_id)
        .collect())
}
