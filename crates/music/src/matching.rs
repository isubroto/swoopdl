//! Compare supplied catalog entries locally.
use crate::{Song, metadata, text};

pub fn similarity(a: &Song, b: &Song) -> f64 {
    let key = |s: &Song| text::slugify(&metadata::title(s));
    text::ratio(&key(a), &key(b))
}
