//! Public embed metadata. No scripts, media or preview links are loaded.
pub fn track_url(id: &str) -> String {
    format!("https://open.spotify.com/track/{id}")
}

use crate::{Result, Track};
use anyhow::{Context, bail, ensure};
use scraper::{Html, Selector};
use serde_json::{Value, json};

pub(super) async fn fetch(path: &str, skip: bool) -> Result<Vec<Track>> {
    let mut parts = path.split('/');
    let kind = match parts.next() {
        Some("tracks") => "track",
        Some("albums") => "album",
        Some("artists") => "artist",
        Some("playlists") => "playlist",
        _ => bail!("Unsupported Spotify resource"),
    };
    let id = parts.next().context("Missing Spotify ID")?;
    let url = url::Url::parse(&format!("https://open.spotify.com/embed/{kind}/{id}"))?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(30))
        .build()?;
    let body = super::official::response(&client, &url, None).await?;
    let html = std::str::from_utf8(&body)?;
    parse(html, kind, id, skip)
}

pub(super) fn state(html: &str) -> Result<Value> {
    let doc = Html::parse_document(html);
    let selector = Selector::parse("script#__NEXT_DATA__").unwrap();
    let script = doc
        .select(&selector)
        .next()
        .context("Spotify embed unavailable. Try SDL_SPOTIFY_TOKEN")?;
    Ok(serde_json::from_str(&script.text().collect::<String>())?)
}

pub fn parse(html: &str, kind: &str, id: &str, skip: bool) -> Result<Vec<Track>> {
    let state = state(html)?;
    let entity = state
        .pointer("/props/pageProps/state/data/entity")
        .context("Missing Spotify entity")?;
    ensure!(
        entity["uri"] == format!("spotify:{kind}:{id}"),
        "Unexpected Spotify entity"
    );
    let rows = match kind {
        "track" => std::slice::from_ref(entity),
        "album" | "playlist" | "artist" => entity["trackList"]
            .as_array()
            .context("Missing Spotify track list")?
            .as_slice(),
        _ => bail!("Unsupported Spotify resource"),
    };
    let mut songs = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let uri = row["uri"].as_str().context("Missing Spotify URI")?;
        if uri.starts_with("spotify:episode:") || uri.starts_with("spotify:local:") {
            continue;
        }
        let track = uri
            .strip_prefix("spotify:track:")
            .context("Unexpected Spotify URI")?;
        let url = track_url(track);
        crate::catalog::track_id(&url)?;
        let explicit = row["isExplicit"]
            .as_bool()
            .context("Missing explicit flag")?;
        if skip && explicit {
            continue;
        }
        let name = row["title"]
            .as_str()
            .or_else(|| row["name"].as_str())
            .context("Missing title")?
            .to_owned();
        let artists = if let Some(artists) = row["artists"].as_array().filter(|a| !a.is_empty()) {
            artists
                .iter()
                .filter_map(|a| a["name"].as_str().or_else(|| a.as_str()))
                .map(str::to_owned)
                .collect()
        } else {
            row["subtitle"]
                .as_str()
                .filter(|s| !s.is_empty())
                .into_iter()
                .map(str::to_owned)
                .collect()
        };
        let mut fields = std::collections::BTreeMap::new();
        if let Some(url) = row
            .pointer("/coverArt/sources/0/url")
            .or_else(|| row.pointer("/visualIdentity/image/0/url"))
            .or_else(|| {
                (kind == "album")
                    .then(|| entity.pointer("/coverArt/sources/0/url"))
                    .flatten()
            })
            .and_then(Value::as_str)
        {
            fields.insert("cover_url".into(), json!(url));
        }
        if let Some(ms) = row["duration"].as_u64() {
            fields.insert("duration".into(), json!(ms / 1000));
        }
        if kind != "track" {
            fields.insert("list_position".into(), json!(index + 1));
            fields.insert("list_length".into(), json!(rows.len()));
            fields.insert("list_name".into(), entity["title"].clone());
            if kind == "album" {
                fields.insert("album_name".into(), entity["title"].clone());
                fields.insert("album_id".into(), json!(id));
                fields.insert("track_number".into(), json!(index + 1));
            }
        }
        songs.push(Track {
            name,
            artists,
            url,
            explicit,
            fields,
        });
    }
    Ok(songs)
}
