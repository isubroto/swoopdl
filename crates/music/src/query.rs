use anyhow::{Result, bail, ensure};
use url::Url;
pub(crate) fn resource(input: &str) -> Result<String> {
    let u = Url::parse(input.trim())?;
    ensure!(
        u.origin().ascii_serialization() == "https://open.spotify.com"
            && u.username().is_empty()
            && u.password().is_none(),
        "Expected a Spotify HTTPS link"
    );
    let parts: Vec<_> = u.path().trim_matches('/').split('/').collect();
    let (kind, id) = match parts.as_slice() {
        [kind, id] => (*kind, *id),
        [locale, kind, id] if locale.starts_with("intl-") => (*kind, *id),
        _ => bail!("Expected a track, artist, album or playlist"),
    };
    ensure!(
        id.len() == 22 && id.bytes().all(|b| b.is_ascii_alphanumeric()),
        "Invalid Spotify ID"
    );
    Ok(match kind {
        "track" => format!("tracks/{id}"),
        "artist" => format!("artists/{id}/albums"),
        "album" => format!("albums/{id}/tracks"),
        "playlist" => format!("playlists/{id}/items"),
        _ => bail!("Unsupported Spotify link"),
    })
}

pub fn recognizes(input: &str) -> bool {
    resource(input).is_ok()
}
