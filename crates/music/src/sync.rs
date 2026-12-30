use crate::{Song, archive};

/// Preserve incoming order and duplicates. Never remove local data.
pub fn additions<'a>(previous: &[Song], incoming: &'a [Song]) -> Vec<&'a Song> {
    let known = archive::urls(previous);
    incoming
        .iter()
        .filter(|s| !known.contains(s.url.as_str()))
        .collect()
}
