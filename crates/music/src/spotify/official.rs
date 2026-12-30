use crate::{Artist, Track, recognizes};
use anyhow::{Result, bail, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::time::Duration;
use url::Url;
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

pub(crate) async fn fetch(path: &str, skip_explicit: bool) -> Result<Vec<Track>> {
    let token = std::env::var("SDL_SPOTIFY_TOKEN")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("Set SDL_SPOTIFY_TOKEN before starting Swoopdl"))?;
    let url = Url::parse(&format!("https://api.spotify.com/v1/{path}"))?;
    collect(url, &token, skip_explicit).await
}

pub(crate) async fn collect(mut url: Url, token: &str, skip: bool) -> Result<Vec<Track>> {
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
            let link = super::web::track_url(&s.id);
            ensure!(s.id.len() == 22 && recognizes(&link), "Invalid track ID");
            tracks.push(Track {
                name: s.name,
                artists: s.artists.into_iter().map(|a| a.name).collect(),
                explicit: s.explicit,
                url: link,
                fields: crate::catalog::from_api(song),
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
