//! Spotify catalog metadata. No media requests.
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{io::Write, path::Path, time::Duration};
use url::Url;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Track {
    pub name: String,
    pub artists: Vec<String>,
    pub url: String,
    pub explicit: bool,
}

fn resource(input: &str) -> Result<String> {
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
        _ => bail!("Expected a track, album or playlist"),
    };
    ensure!(
        id.len() == 22 && id.bytes().all(|b| b.is_ascii_alphanumeric()),
        "Invalid Spotify ID"
    );
    Ok(match kind {
        "track" => format!("tracks/{id}"),
        "album" => format!("albums/{id}/tracks"),
        "playlist" => format!("playlists/{id}/items"),
        _ => bail!("Unsupported Spotify link"),
    })
}

pub fn recognizes(input: &str) -> bool {
    resource(input).is_ok()
}

async fn page(client: &reqwest::Client, url: &Url, token: &str) -> Result<Value> {
    for attempt in 0..3 {
        let mut delay = 1 << attempt;
        match client.get(url.clone()).bearer_auth(token).send().await {
            Ok(mut r) if r.status().is_success() => {
                let mut data = Vec::new();
                while let Some(chunk) = r.chunk().await? {
                    ensure!(
                        chunk.len() <= 16 * 1024 * 1024 - data.len(),
                        "Spotify page exceeds 16 MiB"
                    );
                    data.extend_from_slice(&chunk);
                }
                return Ok(serde_json::from_slice(&data)?);
            }
            Ok(r) if r.status().is_server_error() || r.status().as_u16() == 429 => {
                if let Some(seconds) = r
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<u64>().ok())
                {
                    ensure!(seconds <= 60, "Rate limited. Retry after {seconds} seconds");
                    delay = seconds;
                }
            }
            Ok(r) => bail!("Spotify returned {}", r.status()),
            Err(e) if e.is_timeout() || e.is_connect() => {}
            Err(_) => bail!("Spotify request failed"),
        }
        if attempt < 2 {
            tokio::time::sleep(Duration::from_secs(delay)).await;
        }
    }
    bail!("Spotify unavailable after three attempts")
}

pub async fn lookup(input: &str, skip_explicit: bool) -> Result<Vec<Track>> {
    let path = resource(input)?;
    let token = std::env::var("SDL_SPOTIFY_TOKEN")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("Set SDL_SPOTIFY_TOKEN before starting Swoopdl"))?;
    let url = Url::parse(&format!("https://api.spotify.com/v1/{path}"))?;
    collect(url, &token, skip_explicit).await
}

async fn collect(mut url: Url, token: &str, skip: bool) -> Result<Vec<Track>> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()?;
    let mut tracks = Vec::new();
    let mut seen = std::collections::HashSet::new();
    loop {
        ensure!(seen.insert(url.clone()), "Repeated Spotify page");
        let data = page(&client, &url, token).await?;
        let items = if url.path().ends_with("/items") || url.path().ends_with("/tracks") {
            data["items"]
                .as_array()
                .ok_or_else(|| anyhow::anyhow!("Missing Spotify items"))?
                .as_slice()
        } else {
            std::slice::from_ref(&data)
        };
        for row in items {
            let song = row.get("item").or_else(|| row.get("track")).unwrap_or(row);
            if song.is_null() || song["is_local"] == true || song["type"] == "episode" {
                continue;
            }
            #[derive(Deserialize)]
            struct Artist {
                name: String,
            }
            #[derive(Deserialize)]
            struct Song {
                id: String,
                name: String,
                artists: Vec<Artist>,
                explicit: bool,
            }
            let s = Song::deserialize(song)?;
            if skip && s.explicit {
                continue;
            }
            let link = format!("https://open.spotify.com/track/{}", s.id);
            ensure!(s.id.len() == 22 && recognizes(&link), "Invalid track ID");
            tracks.push(Track {
                name: s.name,
                artists: s.artists.into_iter().map(|a| a.name).collect(),
                explicit: s.explicit,
                url: link,
            });
        }
        if data["next"].is_null() {
            break;
        }
        let next = Url::parse(data["next"].as_str().unwrap_or_default())?;
        ensure!(
            next.origin() == url.origin()
                && next.path() == url.path()
                && next.username().is_empty()
                && next.password().is_none(),
            "Unexpected pagination URL"
        );
        url = next;
    }
    Ok(tracks)
}

/// Publish only complete exports. Refuse collisions even if another writer wins the race.
pub fn save(path: &Path, tracks: &[Track]) -> Result<()> {
    ensure!(!tracks.is_empty(), "No tracks selected");
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("m3u8"))
    {
        writeln!(file, "#EXTM3U")?;
        for track in tracks {
            let title =
                format!("{} - {}", track.artists.join(", "), track.name).replace(['\r', '\n'], " ");
            writeln!(file, "#EXTINF:-1,{title}\n{}", track.url)?;
        }
    } else {
        serde_json::to_writer_pretty(&mut file, tracks)?;
    }
    file.as_file().sync_all()?;
    file.persist_noclobber(path)?;
    Ok(())
}

#[cfg(test)]
mod tests;
