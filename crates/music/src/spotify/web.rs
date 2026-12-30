//! Public share links. API requests use the official client.
pub fn track_url(id: &str) -> String {
    format!("https://open.spotify.com/track/{id}")
}
