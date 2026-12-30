//! Configuration identifiers only. No external retrieval.
pub mod bandcamp;
pub mod piped;
pub mod sliderkz;
pub mod soundcloud;
pub mod youtube;
pub mod ytmusic;

pub const NAMES: &[&str] = &[
    ytmusic::NAME,
    youtube::NAME,
    soundcloud::NAME,
    bandcamp::NAME,
    piped::NAME,
    sliderkz::NAME,
];
