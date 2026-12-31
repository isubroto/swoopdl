//! Extract text from supplied HTML or synchronized text files.
pub mod azlyrics;
pub mod genius;
pub mod live;
pub mod musixmatch;
pub mod synced;

use crate::Result;
use anyhow::{Context, bail};
use scraper::{Html, Selector};

/// Convert selected blocks to text without running scripts or following links.
fn blocks(html: &str, selector: &str) -> Vec<String> {
    let doc = Html::parse_document(html);
    let selector = Selector::parse(selector).expect("static lyrics selector");
    doc.select(&selector)
        .filter_map(|element| {
            let mut text = String::new();
            for node in element.descendants() {
                if !node.value().is_text()
                    && !node.value().as_element().is_some_and(|e| e.name() == "br")
                {
                    continue;
                }
                if node.ancestors().any(|a| {
                    a.value().as_element().is_some_and(|e| {
                        matches!(e.name(), "script" | "style" | "noscript")
                            || e.attr("class")
                                .is_some_and(|s| s.starts_with("LyricsHeader__Container"))
                    })
                }) {
                    continue;
                }
                if let Some(t) = node.value().as_text() {
                    text.push_str(t)
                } else {
                    text.push('\n')
                }
            }
            let text = text.trim();
            (!text.is_empty()).then(|| text.to_owned())
        })
        .collect()
}

pub fn extract(provider: &str, source: &str) -> Result<String> {
    let result = match provider {
        genius::NAME => genius::extract(source),
        azlyrics::NAME => azlyrics::extract(source),
        musixmatch::NAME => musixmatch::extract(source),
        synced::NAME => synced::extract(source),
        _ => bail!("Unknown lyrics provider"),
    };
    result.context("No lyrics found in supplied file")
}

pub const NAMES: &[&str] = &[genius::NAME, azlyrics::NAME, musixmatch::NAME];
