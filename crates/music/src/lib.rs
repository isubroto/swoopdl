//! Spotify catalog metadata. No media requests.
pub mod archive;
pub mod catalog;
pub mod lrc;
pub mod lyrics;
pub mod m3u;
pub mod matching;
pub mod metadata;
pub mod model;
pub mod options;
pub mod pipeline;
pub mod providers;
pub mod query;
pub mod spotify;
pub mod sync;
pub mod text;

pub use model::{Album, Artist, Playlist, Result, Saved, Song, Track};
pub use options::Options;
pub use pipeline::{lookup, lookup_with, save};
pub use query::recognizes;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Started,
    Loaded(usize),
    Failed,
}

#[cfg(test)]
mod tests;

pub mod controls;
