pub(crate) mod official;
pub mod web;

/// Remote clients may only access public embeds, never the host's account or files.
pub async fn public_lookup(link: &str, skip: bool) -> crate::Result<Vec<crate::Track>> {
    web::fetch(&crate::query::resource(link)?, skip).await
}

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
        anyhow::ensure!(
            !path.starts_with("search?") && path != "me/tracks",
            "Search and saved tracks require SDL_SPOTIFY_TOKEN"
        );
        web::fetch(path, skip).await
    }
}

pub fn collection(input: &str) -> bool {
    crate::query::resource(input).is_ok_and(|p| !p.starts_with("tracks/"))
}

/// Public collection embeds may contain fewer rows than the authenticated API.
pub fn public_collection(input: &str) -> bool {
    collection(input) && token().is_none()
}
