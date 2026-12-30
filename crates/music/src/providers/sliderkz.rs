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
