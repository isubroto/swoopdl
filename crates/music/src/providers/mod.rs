//! Offline provider parsing and opt-in network search.
mod live;
pub(crate) use live::Live;
pub use live::SearchBackend;
pub mod bandcamp;
pub mod piped;
pub mod sliderkz;
pub mod soundcloud;
pub mod youtube;
pub mod ytmusic;

use crate::Result;
use anyhow::{Context, bail};
use serde_json::Value;
use std::{future::Future, pin::Pin};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    Songs,
    Videos,
    Isrc,
}

pub type ProviderFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

pub trait SearchProvider: Send + Sync {
    /// Independent search endpoints can still yield matches when one pass fails.
    fn independent_passes(&self) -> bool {
        false
    }
    fn watch_url(&self, row: &Candidate) -> String;
    fn search<'a>(&'a self, query: &'a str, filter: Filter) -> ProviderFuture<'a, Vec<Candidate>>;
    fn views<'a>(&'a self, id: &'a str) -> ProviderFuture<'a, u64>;
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Candidate {
    pub source: &'static str,
    pub result_id: String,
    #[serde(skip)]
    pub(crate) link: Option<String>,
    pub name: String,
    pub author: String,
    pub artists: Vec<String>,
    pub duration: f64,
    pub album: Option<String>,
    pub views: Option<u64>,
    pub explicit: Option<bool>,
    pub verified: bool,
}

impl Candidate {
    fn new(
        source: &'static str,
        result_id: String,
        name: &str,
        author: &str,
        duration: f64,
    ) -> Option<Self> {
        if result_id.trim().is_empty()
            || name.trim().is_empty()
            || !duration.is_finite()
            || duration < 0.0
        {
            return None;
        }
        Some(Self {
            source,
            result_id,
            link: None,
            name: name.into(),
            author: author.into(),
            duration,
            artists: vec![],
            album: None,
            views: None,
            explicit: None,
            verified: false,
        })
    }
}

fn string(v: &Value) -> Option<String> {
    v.as_str().map(str::to_owned)
}
fn id(v: &Value) -> Option<String> {
    string(v).or_else(|| v.as_u64().map(|n| n.to_string()))
}
fn count(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str()?.parse().ok())
}
fn duration(v: &Value) -> Option<f64> {
    if let Some(n) = v.as_f64() {
        return Some(n);
    }
    let raw = v.as_str()?;
    if raw.matches(':').count() > 2 {
        return None;
    }
    raw.split(':').try_fold(0.0, |total, part| {
        Some(total * 60.0 + part.parse::<u32>().ok()? as f64)
    })
}

/// Keep source ordering. Ignore unavailable entries without discarding the rest of the page.
type Parser = fn(&Value) -> Option<Candidate>;
pub fn parse(source: &str, data: &Value) -> Result<Vec<Candidate>> {
    let (rows, parser): (&Value, Parser) = match source {
        youtube::NAME => (&data["entries"], youtube::parse),
        ytmusic::NAME => (&data["results"], ytmusic::parse),
        soundcloud::NAME => (&data["collection"], soundcloud::parse),
        bandcamp::NAME => (&data["results"], bandcamp::parse),
        piped::NAME if data["filter"] == "music_songs" => {
            (&data["items"], |r| piped::parse(r, true))
        }
        piped::NAME => (&data["items"], |r| piped::parse(r, false)),
        sliderkz::NAME | "slider.kz" => (&data["audios"][""], sliderkz::parse),
        _ => bail!("Unknown metadata provider"),
    };
    if source == bandcamp::NAME && data.is_object() && rows.is_null() {
        return Ok(vec![parser(data).context("Invalid Bandcamp track")?]);
    }
    let rows = data
        .as_array()
        .or_else(|| rows.as_array())
        .context("Expected a provider result list")?;
    Ok(rows.iter().filter_map(parser).collect())
}

pub const NAMES: &[&str] = &[
    ytmusic::NAME,
    youtube::NAME,
    soundcloud::NAME,
    bandcamp::NAME,
    piped::NAME,
    sliderkz::NAME,
];
