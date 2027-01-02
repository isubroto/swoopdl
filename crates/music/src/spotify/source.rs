use super::{guest::Guest, official};
use crate::{Result, Song, catalog, query};
use anyhow::{Context, bail, ensure};
use std::{collections::HashSet, path::Path};
use url::Url;

pub struct Access {
    pub playlist_numbering: bool,
    pub playlist_retain_track_cover: bool,
    pub track_cache: Option<std::path::PathBuf>,
    pub token: Option<String>,
    pub retries: usize,
    pub album_type: Option<String>,
    pub ignore_albums: Vec<String>,
    pub fetch_albums: bool,
}
impl Default for Access {
    fn default() -> Self {
        Self {
            playlist_numbering: false,
            playlist_retain_track_cover: false,
            track_cache: None,
            token: super::token(),
            retries: 2,
            album_type: None,
            ignore_albums: vec![],
            fetch_albums: false,
        }
    }
}

enum Source {
    Link(String),
    Search(&'static str, String, usize),
    Private(&'static str),
}

fn parse(input: &str) -> Result<Source> {
    let input = input.trim();
    let private = match input {
        "saved" => Some("me/tracks"),
        "all-user-playlists" => Some("me/playlists#owned"),
        "all-saved-playlists" => Some("me/playlists#saved"),
        "all-user-saved-albums" => Some("me/albums"),
        "all-user-followed-artists" => Some("me/following?type=artist&limit=50"),
        _ => None,
    };
    if let Some(path) = private {
        return Ok(Source::Private(path));
    }
    if let Some(uri) = input.strip_prefix("spotify:") {
        let (kind, id) = uri.split_once(':').context("Invalid Spotify URI")?;
        ensure!(!id.contains(['/', ':', '?', '#']), "Invalid Spotify URI");
        return parse(&format!("https://open.spotify.com/{kind}/{id}"));
    }
    if input.contains("://") {
        let url = Url::parse(input)?;
        if let Some(id) = url
            .path()
            .strip_prefix("/user/")
            .map(|s| s.trim_end_matches('/'))
        {
            ensure!(
                url.origin().ascii_serialization() == "https://open.spotify.com"
                    && url.username().is_empty()
                    && url.password().is_none()
                    && valid_user(id),
                "Invalid Spotify user"
            );
            return Ok(Source::Link(format!("users/{id}/playlists")));
        }
        return Ok(Source::Link(query::resource(input)?));
    }
    let (kind, term, count) = match input.split_once(':') {
        Some(("search", q)) => ("track", q, 10),
        Some(("album", q)) => ("album", q, 1),
        Some(("artist", q)) => ("artist", q, 1),
        Some(("playlist", q)) => ("playlist", q, 1),
        Some(_) => bail!("Unsupported Spotify input"),
        None => {
            ensure!(
                !input.contains(['/', '\\', '|'])
                    && !catalog::is_catalog(Path::new(input))
                    && !input.starts_with('.')
                    && !Path::new(input).exists(),
                "Expected a Spotify link or search text"
            );
            ("track", input, 1)
        }
    };
    ensure!(!term.trim().is_empty(), "Missing search text");
    Ok(Source::Search(kind, term.trim().into(), count))
}

fn valid_user(id: &str) -> bool {
    !id.is_empty()
        && id != "."
        && id != ".."
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

async fn expand(input: &str) -> Result<String> {
    let http = official::client()?;
    let mut url = Url::parse(input)?;
    for _ in 0..5 {
        ensure!(
            url.scheme() == "https"
                && url.port().is_none()
                && url.username().is_empty()
                && url.password().is_none(),
            "Invalid Spotify redirect"
        );
        match url.host_str() {
            Some("open.spotify.com") => return Ok(url.to_string()),
            Some("spotify.link" | "spotify.app.link") => {}
            _ => bail!("Unexpected Spotify redirect"),
        }
        let response = http.get(url.clone()).send().await?;
        ensure!(
            response.status().is_redirection(),
            "Spotify short link did not redirect"
        );
        url = url.join(
            response
                .headers()
                .get("location")
                .context("Missing redirect")?
                .to_str()?,
        )?;
    }
    bail!("Too many Spotify redirects")
}

impl Access {
    pub async fn load(&self, input: &str, skip: bool) -> Result<Vec<Song>> {
        if !input.contains("://") && catalog::is_catalog(Path::new(input)) {
            let rows = catalog::local(input, skip).await?;
            return self.finish(rows, skip).await;
        }
        self.lookup(input, skip).await
    }

    pub async fn lookup(&self, input: &str, skip: bool) -> Result<Vec<Song>> {
        let input = input.trim();
        if input.contains('|')
            || input.starts_with("https://")
                && Url::parse(input).is_ok_and(|u| {
                    matches!(
                        u.host_str(),
                        Some("music.youtube.com" | "www.youtube.com" | "youtube.com")
                    )
                })
        {
            let rows = self.mapped(input).await?;
            return self.finish(rows, skip).await;
        }
        let expanded;
        let input = if input.starts_with("https://spotify.link/") {
            expanded = expand(input).await?;
            &expanded
        } else {
            input
        };
        let rows = self.resolve(parse(input)?, skip).await?;
        self.finish(rows, skip).await
    }

    async fn finish(&self, mut rows: Vec<Song>, skip: bool) -> Result<Vec<Song>> {
        if self.fetch_albums {
            let mut albums = HashSet::new();
            let mut urls: HashSet<_> = rows.iter().map(|s| s.url.clone()).collect();
            for id in rows
                .iter()
                .filter_map(|s| s.fields.get("album_id")?.as_str().map(str::to_owned))
                .collect::<Vec<_>>()
            {
                if albums.insert(id.clone()) {
                    ensure!(
                        id.len() == 22 && id.bytes().all(|b| b.is_ascii_alphanumeric()),
                        "Invalid Spotify album ID"
                    );
                    let extra = self
                        .resolve(Source::Link(format!("albums/{id}/tracks")), skip)
                        .await?;
                    rows.extend(extra.into_iter().filter(|s| urls.insert(s.url.clone())));
                }
            }
        }
        rows.retain(|song| {
            if skip && song.explicit {
                return false;
            }
            let field = |k: &str| {
                song.fields
                    .get(k)
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
            };
            self.album_type
                .as_ref()
                .is_none_or(|kind| field("album_type").eq_ignore_ascii_case(kind))
                && !self.ignore_albums.iter().any(|term| {
                    field("album_name")
                        .to_lowercase()
                        .contains(&term.to_lowercase())
                })
        });
        if self.playlist_numbering || self.playlist_retain_track_cover {
            catalog::number_playlist(&mut rows, self.playlist_retain_track_cover);
        }
        Ok(rows)
    }

    async fn resolve(&self, source: Source, skip: bool) -> Result<Vec<Song>> {
        // Only cache single-track metadata. Never trust a cached media override.
        if let Some(dir) = &self.track_cache
            && let Source::Link(path) = &source
            && let Some(id) = path.strip_prefix("tracks/")
        {
            let file = dir
                .join(if self.token.is_some() {
                    "official"
                } else {
                    "guest"
                })
                .join(format!("{id}.json"));
            let mut rows = if file.try_exists()? {
                let rows = catalog::read(&file)?;
                ensure!(
                    rows.len() == 1
                        && catalog::track_id(&rows[0].url)? == id
                        && !rows[0].fields.contains_key("download_url"),
                    "Invalid Spotify track cache"
                );
                rows
            } else {
                let rows = self.request(source, false).await?;
                if rows.len() == 1 {
                    std::fs::create_dir_all(file.parent().context("Missing cache folder")?)?;
                    crate::save(&file, &rows)?;
                }
                rows
            };
            rows.retain(|s| !skip || !s.explicit);
            return Ok(rows);
        }
        self.request(source, skip).await
    }

    async fn request(&self, source: Source, skip: bool) -> Result<Vec<Song>> {
        if let Some(token) = &self.token {
            let path = match source {
                Source::Link(path) => path,
                Source::Private(path) => path.into(),
                Source::Search(kind, q, n) => {
                    let params = url::form_urlencoded::Serializer::new(String::new())
                        .append_pair("type", kind)
                        .append_pair("limit", &n.to_string())
                        .append_pair("q", &q)
                        .finish();
                    format!("search?{params}")
                }
            };
            return official::fetch(
                &path,
                skip,
                token,
                self.retries,
                self.playlist_numbering || self.playlist_retain_track_cover,
            )
            .await;
        }
        let (guest, uris) = match source {
            Source::Private(_) => bail!(
                "Private Spotify libraries require --user-auth, --auth-token or SDL_SPOTIFY_TOKEN"
            ),
            Source::Link(path) => {
                let guest = Guest::new(&path, self.retries).await?;
                let (kind, id) = path.split_once('/').context("Invalid Spotify link")?;
                let uri = format!(
                    "spotify:{}:{}",
                    kind.trim_end_matches('s'),
                    id.split('/').next().unwrap_or_default()
                );
                (guest, vec![uri])
            }
            Source::Search(kind, q, n) => {
                let guest = Guest::new("", self.retries).await?;
                let uris = guest.search(kind, &q, n).await?;
                (guest, uris)
            }
        };
        let mut rows = vec![];
        for uri in uris {
            if uri.starts_with("spotify:artist:") || uri.starts_with("spotify:user:") {
                for child in guest.collections(&uri).await? {
                    rows.extend(guest.tracks(&child).await?)
                }
            } else {
                rows.extend(guest.tracks(&uri).await?)
            }
        }
        // Playlist summaries omit release type. Resolve it once per album only on demand.
        if self.album_type.is_some() {
            let mut types = std::collections::HashMap::new();
            for song in &mut rows {
                if song.fields.contains_key("album_type") {
                    continue;
                }
                let Some(id) = song.fields.get("album_id").and_then(|v| v.as_str()) else {
                    continue;
                };
                if !types.contains_key(id) {
                    let kind = guest.album_type(id).await?;
                    types.insert(id.to_owned(), kind);
                }
                song.fields
                    .insert("album_type".into(), types[id].clone().into());
            }
        }
        rows.retain(|s| !skip || !s.explicit);
        Ok(rows)
    }
}

impl Access {
    async fn mapped(&self, input: &str) -> Result<Vec<Song>> {
        let (media, spotify) = input
            .split_once('|')
            .map_or((input, None), |(a, b)| (a.trim(), Some(b.trim())));
        let url = Url::parse(media)?;
        ensure!(
            url.scheme() == "https"
                && url.username().is_empty()
                && url.password().is_none()
                && url.port().is_none(),
            "Invalid media URL"
        );
        let host = url.host_str().context("Missing media host")?;
        let youtube = matches!(
            host,
            "music.youtube.com" | "www.youtube.com" | "youtube.com"
        );
        let query = |key: &str| {
            url.query_pairs()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.into_owned())
        };
        let playlist = if youtube && url.path() == "/playlist" {
            query("list")
        } else if youtube {
            url.path().strip_prefix("/browse/VL").map(str::to_owned)
        } else {
            None
        };
        let valid = |id: &str| {
            !id.is_empty()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        };
        let source = spotify.map(query::resource).transpose()?;
        if playlist.is_none()
            && let Some(path) = &source
        {
            let video =
                youtube && url.path() == "/watch" && query("v").is_some_and(|id| valid(&id))
                    || host == "youtu.be" && valid(url.path().trim_start_matches('/'));
            let other = ["soundcloud.com", "bandcamp.com"]
                .iter()
                .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")));
            ensure!(
                path.starts_with("tracks/") && (video || other && url.path().len() > 1),
                "Expected a supported media URL paired with a Spotify track"
            );
            let mut rows = self.resolve(Source::Link(path.clone()), false).await?;
            for row in &mut rows {
                row.fields.insert("download_url".into(), media.into());
            }
            return Ok(rows);
        }
        let list = playlist.is_some();
        let id = if let Some(id) = playlist {
            let kind = if id.starts_with("OLAK5uy_") {
                "albums/"
            } else {
                ensure!(id.starts_with("PL"), "Unsupported YouTube playlist");
                "playlists/"
            };
            ensure!(
                source.as_ref().is_none_or(|s| s.starts_with(kind)),
                "Mismatched Spotify collection type"
            );
            id
        } else {
            ensure!(
                host == "music.youtube.com" && url.path() == "/watch",
                "Expected a YouTube Music link"
            );
            query("v").context("Missing video ID")?
        };
        ensure!(valid(&id), "Invalid YouTube ID");
        let titles = crate::providers::ytmusic::source_titles(&id, list).await?;
        let mut songs = if let Some(path) = source {
            self.resolve(Source::Link(path), false).await?
        } else {
            let mut rows = vec![];
            for (_, term) in &titles {
                let found = self
                    .resolve(Source::Search("track", term.clone(), 1), false)
                    .await?;
                ensure!(found.len() == 1, "No Spotify match for YouTube item");
                rows.extend(found);
            }
            rows
        };
        ensure!(
            songs.len() == titles.len(),
            "Spotify and YouTube lengths differ"
        );
        let songs_len = songs.len() as u64;
        for (index, (song, (video, _))) in songs.iter_mut().zip(titles).enumerate() {
            ensure!(valid(&video), "Invalid video ID");
            if list && spotify.is_some() {
                ensure!(
                    song.fields.get("list_position").and_then(|v| v.as_u64())
                        == Some(index as u64 + 1)
                        && song.fields.get("list_length").and_then(|v| v.as_u64())
                            == Some(songs_len),
                    "Spotify list contains unavailable items"
                );
            }
            song.fields.insert(
                "download_url".into(),
                format!("https://music.youtube.com/watch?v={video}").into(),
            );
        }
        Ok(songs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn inputs_and_private_access() {
        let access = Access {
            token: None,
            ..Access::default()
        };
        for q in [
            "saved",
            "all-user-playlists",
            "all-saved-playlists",
            "all-user-followed-artists",
            "all-user-saved-albums",
        ] {
            assert!(matches!(parse(q), Ok(Source::Private(_))));
            assert!(
                access
                    .lookup(q, false)
                    .await
                    .unwrap_err()
                    .to_string()
                    .contains("--user-auth")
            );
        }
        for q in [
            "",
            "album:",
            "unknown:input",
            "missing.spotdl",
            "dir/file.json",
            "https://open.spotify.com.evil/user/test",
            "spotify:track:bad",
            "https://open.spotify.com/user/a/b",
        ] {
            assert!(parse(q).is_err(), "{q}");
        }
        for q in ["playlist:test", "album:test", "artist:test", "test artist"] {
            assert!(matches!(parse(q), Ok(Source::Search(_, _, 1))));
        }
        assert!(matches!(
            parse("search:test"),
            Ok(Source::Search("track", _, 10))
        ));
        assert!(
            matches!(parse("spotify:user:test"),Ok(Source::Link(p)) if p=="users/test/playlists")
        );
        assert!(
            matches!(parse("spotify:album:3n3Ppam7vgaVa1iaRUc9Lp"),Ok(Source::Link(p)) if p.ends_with("/tracks"))
        );
        for input in [
            "https://evil.com/watch?v=123|https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp",
            "https://youtube.com/playlist?list=PLabc|https://open.spotify.com/album/3n3Ppam7vgaVa1iaRUc9Lp",
        ] {
            assert!(access.lookup(input, false).await.is_err());
        }
    }
    #[tokio::test]
    async fn album_filters_keep_order_and_duplicates() {
        let access = Access {
            album_type: Some("album".into()),
            ignore_albums: vec!["DELUXE".into()],
            ..Access::default()
        };
        let mut rows = vec![];
        for (name, kind) in [
            ("First", "album"),
            ("New Deluxe", "album"),
            ("Skip", "single"),
            ("Last", "album"),
        ] {
            rows.push(serde_json::from_value(serde_json::json!({"name":name,"artists":["A"],"explicit":false,"url":"https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp","album_type":kind,"album_name":name})).unwrap());
        }
        let rows = access.finish(rows, false).await.unwrap();
        assert_eq!(
            rows.iter().map(|s| &s.name).collect::<Vec<_>>(),
            ["First", "Last"]
        );
    }
}

#[tokio::test]
async fn cached_guest_track() {
    let dir = tempfile::tempdir().unwrap();
    let access = Access {
        track_cache: Some(dir.path().to_owned()),
        token: None,
        ..Access::default()
    };
    let path = dir.path().join("guest/3n3Ppam7vgaVa1iaRUc9Lp.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let url = "https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp";
    let mut row = serde_json::json!({"name":"A","artists":["B"],"url":url,"explicit":true});
    std::fs::write(&path, serde_json::json!([row]).to_string()).unwrap();
    assert_eq!(access.lookup(url, false).await.unwrap().len(), 1);
    assert!(access.lookup(url, true).await.unwrap().is_empty());
    let pair = access
        .lookup(&format!("https://youtu.be/abc|{url}"), false)
        .await
        .unwrap();
    assert_eq!(pair[0].fields["download_url"], "https://youtu.be/abc");
    row["download_url"] = "https://untrusted.invalid/".into();
    std::fs::write(path, serde_json::json!([row]).to_string()).unwrap();
    assert!(access.lookup(url, false).await.is_err());
}
