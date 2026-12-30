use crate::{Artist, Track, recognizes};
use anyhow::{Result, bail, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::time::Duration;
use url::Url;
async fn page(client: &reqwest::Client, url: &Url, token: &str) -> Result<Value> {
    Ok(serde_json::from_slice(
        &response(client, url, Some(token)).await?,
    )?)
}

pub(super) async fn response(
    client: &reqwest::Client,
    url: &Url,
    token: Option<&str>,
) -> Result<Vec<u8>> {
    for attempt in 0..3 {
        let mut delay = 1 << attempt;
        let mut request = client.get(url.clone());
        if let Some(token) = token {
            request = request.bearer_auth(token);
        } else {
            request = request.header("Accept", "text/html");
        }
        match request.send().await {
            Ok(mut r) if r.status().is_success() => {
                let mut data = Vec::new();
                while let Some(chunk) = r.chunk().await? {
                    ensure!(
                        chunk.len() <= 16 * 1024 * 1024 - data.len(),
                        "Spotify page exceeds 16 MiB"
                    );
                    data.extend_from_slice(&chunk);
                }
                return Ok(data);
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

pub(super) async fn fetch(path: &str, skip_explicit: bool, token: &str) -> Result<Vec<Track>> {
    let url = Url::parse(&format!("https://api.spotify.com/v1/{path}"))?;
    collect(url, token, skip_explicit).await
}

pub(crate) async fn collect(url: Url, token: &str, skip: bool) -> Result<Vec<Track>> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()?;
    let mut tracks = Vec::new();
    let mut pending = std::collections::VecDeque::from([url]);
    let mut albums = std::collections::HashSet::new();
    while let Some(mut url) = pending.pop_front() {
        let album_tracks = url.path().contains("/albums/") && url.path().ends_with("/tracks");
        let artist = url.path().ends_with("/albums");
        let search = url.path().ends_with("/search");
        let mut position = 0usize;
        let mut seen = std::collections::HashSet::new();
        loop {
            ensure!(seen.insert(url.clone()), "Repeated Spotify page");
            let data = page(&client, &url, token).await?;
            let data = if search { &data["tracks"] } else { &data };
            let items = if search
                || artist
                || url.path().ends_with("/items")
                || url.path().ends_with("/tracks")
            {
                data["items"]
                    .as_array()
                    .ok_or_else(|| anyhow::anyhow!("Missing Spotify items"))?
                    .as_slice()
            } else {
                std::slice::from_ref(data)
            };
            for row in items {
                if artist {
                    let id = row["id"]
                        .as_str()
                        .ok_or_else(|| anyhow::anyhow!("Missing album ID"))?;
                    ensure!(
                        id.len() == 22 && id.bytes().all(|b| b.is_ascii_alphanumeric()),
                        "Invalid album ID"
                    );
                    if albums.insert(id.to_string()) {
                        pending.push_back(url.join(&format!("/v1/albums/{id}/tracks"))?);
                    }
                    continue;
                }
                position += 1;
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
                let mut fields = crate::catalog::from_api(song);
                if album_tracks
                    && (song["album"].is_null() || song["external_ids"]["isrc"].is_null())
                {
                    let detail =
                        page(&client, &url.join(&format!("/v1/tracks/{}", s.id))?, token).await?;
                    ensure!(detail["id"] == s.id, "Unexpected album track");
                    fields.extend(crate::catalog::from_api(&detail));
                }
                if !search && data["items"].is_array() {
                    fields.insert("list_position".into(), serde_json::json!(position));
                    if let Some(total) = data["total"].as_u64() {
                        fields.insert("list_length".into(), serde_json::json!(total));
                    }
                    if album_tracks && let Some(name) = fields.get("album_name").cloned() {
                        fields.insert("list_name".into(), name);
                    }
                }
                tracks.push(Track {
                    name: s.name,
                    artists: s.artists.into_iter().map(|a| a.name).collect(),
                    explicit: s.explicit,
                    url: link,
                    fields,
                });
            }
            if search || data["next"].is_null() {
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
    }
    Ok(tracks)
}
