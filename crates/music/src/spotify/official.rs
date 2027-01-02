use crate::{Artist, Track, recognizes};
use anyhow::{Result, bail, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::time::Duration;
use url::Url;
async fn page(client: &reqwest::Client, url: &Url, token: &str, retries: usize) -> Result<Value> {
    Ok(serde_json::from_slice(
        &request(client.get(url.clone()).bearer_auth(token), retries).await?,
    )?)
}

pub(super) async fn response(
    client: &reqwest::Client,
    url: &Url,
    token: Option<&str>,
) -> Result<Vec<u8>> {
    let mut request = client.get(url.clone());
    if let Some(token) = token {
        request = request.bearer_auth(token);
    } else {
        request = request.header("Accept", "text/html");
    }
    self::request(request, 2).await
}
pub(super) async fn request(builder: reqwest::RequestBuilder, retries: usize) -> Result<Vec<u8>> {
    for attempt in 0..=retries {
        let mut delay = 1u64 << attempt.min(5);
        match builder
            .try_clone()
            .ok_or_else(|| anyhow::anyhow!("Cannot replay Spotify request"))?
            .send()
            .await
        {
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
        if attempt < retries {
            tokio::time::sleep(Duration::from_secs(delay)).await;
        }
    }
    bail!("Spotify unavailable after retries")
}

pub(super) async fn fetch(
    path: &str,
    skip: bool,
    token: &str,
    retries: usize,
    playlist_tags: bool,
) -> Result<Vec<Track>> {
    let url = Url::parse(&format!("https://api.spotify.com/v1/{path}"))?;
    collect_pages(url, token, skip, retries, playlist_tags).await
}
#[cfg(test)]
pub(crate) async fn collect(url: Url, token: &str, skip: bool) -> Result<Vec<Track>> {
    collect_pages(url, token, skip, 2, false).await
}
async fn collect_pages(
    mut url: Url,
    token: &str,
    skip: bool,
    retries: usize,
    playlist_tags: bool,
) -> Result<Vec<Track>> {
    let client = client()?;
    let mut owner = None;
    if url.path().ends_with("/me/playlists") {
        let mine = url.fragment() == Some("owned");
        url.set_fragment(None);
        let profile = page(&client, &url.join("/v1/me")?, token, retries).await?;
        owner = Some((
            profile["id"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("Missing Spotify user ID"))?
                .to_owned(),
            mine,
        ));
    }
    let mut tracks = Vec::new();
    let mut pending = std::collections::VecDeque::from([url]);
    let mut queued = std::collections::HashSet::new();
    while let Some(mut url) = pending.pop_front() {
        let album_tracks = url.path().contains("/albums/") && url.path().ends_with("/tracks");
        let collections = if url.path().ends_with("/albums") {
            Some("album")
        } else if url.path().ends_with("/playlists") {
            Some("playlist")
        } else if url.path().ends_with("/following") {
            Some("artist")
        } else {
            None
        };
        let search_type = url
            .query_pairs()
            .find(|(k, _)| k == "type")
            .map(|(_, v)| v.into_owned())
            .unwrap_or_else(|| "track".into());
        let search = url.path().ends_with("/search");
        let playlist = if playlist_tags && url.path().ends_with("/items") {
            let mut list = url.clone();
            list.set_query(None);
            list.set_path(url.path().trim_end_matches("/items"));
            Some(page(&client, &list, token, retries).await?)
        } else {
            None
        };
        let mut position = 0usize;
        let mut seen = std::collections::HashSet::new();
        loop {
            ensure!(seen.insert(url.clone()), "Repeated Spotify page");
            let data = page(&client, &url, token, retries).await?;
            let data = if search {
                &data[format!("{search_type}s")]
            } else if collections == Some("artist") {
                &data["artists"]
            } else {
                &data
            };
            let items = if search
                || collections.is_some()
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
                if let Some(kind) = collections
                    .or_else(|| (search && search_type != "track").then_some(search_type.as_str()))
                {
                    let entity = row.get(kind).unwrap_or(row);
                    if kind == "playlist" {
                        if let Some((id, mine)) = &owner {
                            ensure!(entity["owner"]["id"].is_string(), "Missing playlist owner");
                            if (entity["owner"]["id"] == *id) != *mine {
                                continue;
                            }
                        } else if url.path().contains("/users/")
                            && entity["owner"]["id"]
                                != url.path().split('/').nth(3).unwrap_or_default()
                        {
                            continue;
                        }
                    }
                    let id = entity["id"]
                        .as_str()
                        .ok_or_else(|| anyhow::anyhow!("Missing Spotify ID"))?;
                    let path =
                        crate::query::resource(&format!("https://open.spotify.com/{kind}/{id}"))?;
                    if queued.insert(path.clone()) {
                        pending.push_back(url.join(&format!("/v1/{path}"))?);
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
                if let Some(info) = &playlist {
                    for (key, value) in [
                        ("list_name", &info["name"]),
                        ("list_author", &info["owner"]["display_name"]),
                        ("list_cover_url", &info["images"][0]["url"]),
                    ] {
                        if value.is_string() {
                            fields.insert(key.into(), value.clone());
                        }
                    }
                }
                if album_tracks
                    && (song["album"].is_null() || song["external_ids"]["isrc"].is_null())
                {
                    let detail = page(
                        &client,
                        &url.join(&format!("/v1/tracks/{}", s.id))?,
                        token,
                        retries,
                    )
                    .await?;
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

pub(super) fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()?)
}
