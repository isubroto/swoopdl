pub const NAME: &str = "sliderkz";

use super::{Candidate, duration, id};
use serde_json::Value;
pub fn parse(r: &Value) -> Option<Candidate> {
    let mut entry = Candidate::new(
        NAME,
        id(&r["id"])?,
        r["tit_art"].as_str()?,
        "slider.kz",
        duration(&r["duration"])?,
    )?;
    entry.views = Some(1);
    Some(entry)
}

pub(super) async fn search(
    backend: &dyn super::SearchBackend,
    q: &str,
) -> crate::Result<Vec<Candidate>> {
    let mut url = url::Url::parse("https://hayqbhgr.slider.kz/vk_auth.php")?;
    url.query_pairs_mut().append_pair("q", q);
    let page = backend.get(url.clone()).await?;
    let rows = page["audios"][""]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("Missing Slider.kz items"))?;
    Ok(rows
        .iter()
        .filter_map(|r| {
            let mut item = parse(r)?;
            let link = url.join(r["url"].as_str()?).ok()?;
            item.link = Some(super::live::checked_link(link.as_str(), "slider.kz")?.into());
            Some(item)
        })
        .collect())
}
