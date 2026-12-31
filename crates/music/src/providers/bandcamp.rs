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

pub(super) async fn search(
    backend: &dyn super::SearchBackend,
    q: &str,
) -> crate::Result<Vec<Candidate>> {
    let mut url = url::Url::parse("https://bandcamp.com/api/fuzzysearch/2/app_autocomplete")?;
    url.query_pairs_mut()
        .append_pair("q", q)
        .append_pair("param_with_locations", "true");
    let page = backend.get(url).await?;
    let items = page["results"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("Missing Bandcamp results"))?;
    let mut rows = vec![];
    let mut error = None;
    for item in items.iter().filter(|r| r["type"] == "t").take(10) {
        let (Some(band), Some(id)) = (super::count(&item["band_id"]), super::count(&item["id"]))
        else {
            continue;
        };
        let url = url::Url::parse(&format!(
            "https://bandcamp.com/api/mobile/25/tralbum_details?band_id={band}&tralbum_id={id}&tralbum_type=t"
        ))?;
        let data = match backend.get(url).await {
            Ok(data) => data,
            Err(e) => {
                error = Some(e);
                continue;
            }
        };
        if data["tracks"][0]["is_streamable"] == false
            || data.get("id").is_some_and(|v| super::count(v) != Some(id))
        {
            continue;
        }
        if let Some(row) = parse(&data)
            && super::live::checked_link(&row.result_id, "bandcamp.com")
                .is_some_and(|url| url.path().starts_with("/track/"))
        {
            rows.push(row);
        }
    }
    if rows.is_empty()
        && let Some(error) = error
    {
        return Err(error);
    }
    Ok(rows)
}
