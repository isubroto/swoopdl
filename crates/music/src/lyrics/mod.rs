//! Configuration identifiers only. No external retrieval.
pub mod azlyrics;
pub mod genius;
pub mod musixmatch;
pub mod synced;

pub const NAMES: &[&str] = &[genius::NAME, azlyrics::NAME, musixmatch::NAME];
