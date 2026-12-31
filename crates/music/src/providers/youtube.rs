pub const NAME: &str = "youtube";

use super::{Candidate, count, id};
use serde_json::Value;
pub fn parse(r: &Value) -> Option<Candidate> {
    let mut entry = Candidate::new(
        NAME,
        id(&r["id"])?,
        r["title"].as_str().unwrap_or_default(),
        r["uploader"].as_str().unwrap_or_default(),
        r["duration"].as_f64().unwrap_or_default(),
    )?;
    entry.views = Some(count(&r["view_count"]).unwrap_or_default());
    Some(entry)
}

pub(super) async fn search(
    backend: &dyn super::SearchBackend,
    q: &str,
) -> crate::Result<Vec<Candidate>> {
    let page = backend.flat(format!("ytsearch10:{q}")).await?;
    Ok(super::parse(NAME, &page)?
        .into_iter()
        .filter(super::live::video_id)
        .take(10)
        .collect())
}
