pub(crate) mod official;
pub mod web;

fn token() -> Option<String> {
    std::env::var("SDL_SPOTIFY_TOKEN")
        .ok()
        .filter(|t| !t.trim().is_empty())
}

/// Prefer the authenticated, paginated API when configured. Never downgrade failed auth.
pub(crate) async fn fetch(path: &str, skip: bool) -> crate::Result<Vec<crate::Track>> {
    if let Some(token) = token() {
        official::fetch(path, skip, &token).await
    } else {
        web::fetch(path, skip).await
    }
}

/// Public collection embeds may contain fewer rows than the authenticated API.
pub fn public_collection(input: &str) -> bool {
    crate::query::resource(input).is_ok_and(|p| !p.starts_with("tracks/")) && token().is_none()
}
