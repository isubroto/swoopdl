//! Public Spotify web-player metadata. Never reuse account cookies or persist guest sessions.
use super::{official, web};
use crate::{Result, Song};
use anyhow::{Context, bail, ensure};
use serde_json::{Value, json};
use std::collections::HashSet;

// Persisted operation IDs from Spotify's public mobile web client.
fn operation(name: &str) -> Result<&'static str> {
    Ok(match name {
        "queryPlaylist" => "03f129738e6fb8937057a22e59d456fea9583fcc4500ab4abc83532ca0fd992b",
        "queryAlbum" => "25c414874df3152467af0bd43ca50325aeadd4b27b4e6f0b87f7c056a9536b92",
        "queryTrack" => "f2a797d62b1bf3f3aa08c5bbcc963860ab06ee0869e388b1498bb53a39b3b212",
        "queryArtist" => "79eebce13d0dcbe10f59fb7d62e71a6c39fde179d21f0e2b2d8d7cb672aae934",
        "queryUser" | "queryUserPagination" => {
            "5b1399f199da0b45e368dac387ed4688e84a1c59111c835d0776e3a59d8a4395"
        }
        "findTracks" | "findAlbums" | "findArtists" | "findPlaylists" => {
            "d29c93cfb365f4e2b9502275d11cddbe752ceec13e2295c65a0b43c6a79823c2"
        }
        _ => bail!("Unknown Spotify operation"),
    })
}

pub(super) struct Guest {
    http: reqwest::Client,
    session: String,
    retries: usize,
}

impl Guest {
    pub async fn new(path: &str, retries: usize) -> Result<Self> {
        let http = official::client()?;
        let mut parts = path.split('/');
        let kind = parts.next().unwrap_or_default().trim_end_matches('s');
        let id = parts.next().unwrap_or_default();
        let embed = if matches!(kind, "album" | "playlist" | "artist" | "track") && id.len() == 22 {
            format!("{kind}/{id}")
        } else {
            "playlist/37i9dQZF1DXcBWIGoYBM5M".into()
        };
        let url = url::Url::parse(&format!("https://open.spotify.com/embed/{embed}"))?;
        let html = official::request(http.get(url), retries).await?;
        let state = web::state(std::str::from_utf8(&html)?)?;
        let session = &state["props"]["pageProps"]["state"]["settings"]["session"];
        ensure!(
            session["isAnonymous"] == true,
            "Expected anonymous Spotify session"
        );
        let session = session["accessToken"]
            .as_str()
            .context("Missing anonymous Spotify session")?
            .to_owned();
        Ok(Self {
            http,
            session,
            retries,
        })
    }

    async fn query(&self, name: &str, vars: Value) -> Result<Value> {
        let body = json!({"operationName":name,"variables":vars,
            "extensions":{"persistedQuery":{"version":1,"sha256Hash":operation(name)?}}});
        let request = self
            .http
            .post("https://api-partner.spotify.com/pathfinder/v2/query")
            .bearer_auth(&self.session)
            .header("Content-Type", "application/json")
            .body(serde_json::to_vec(&body)?);
        let mut response: Value =
            serde_json::from_slice(&official::request(request, self.retries).await?)?;
        ensure!(
            response["data"].is_object() && response["errors"].is_null(),
            "Spotify public metadata unavailable"
        );
        Ok(response["data"].take())
    }

    pub async fn search(&self, kind: &str, query: &str, count: usize) -> Result<Vec<String>> {
        let (name, key) = match kind {
            "track" => ("findTracks", "tracksV2"),
            "album" => ("findAlbums", "albumsV2"),
            "artist" => ("findArtists", "artists"),
            "playlist" => ("findPlaylists", "playlists"),
            _ => bail!("Unsupported Spotify search"),
        };
        let data = self
            .query(name, json!({"query":query,"offset":0,"limit":count}))
            .await?;
        let items = data["searchV2"][key]["items"]
            .as_array()
            .context("Missing Spotify results")?;
        Ok(items
            .iter()
            .filter_map(|item| item.get("item").unwrap_or(item)["data"]["uri"].as_str())
            .filter(|uri| uri.starts_with(&format!("spotify:{kind}:")))
            .take(count)
            .map(str::to_owned)
            .collect())
    }

    pub async fn album_type(&self, id: &str) -> Result<String> {
        let uri = format!("spotify:album:{id}");
        let data = self
            .query("queryAlbum", json!({"uri":uri,"offset":0,"limit":1}))
            .await?;
        let album = &data["albumUnion"];
        ensure!(album["uri"] == uri, "Unexpected Spotify album");
        Ok(album["type"]
            .as_str()
            .context("Missing Spotify album type")?
            .to_lowercase())
    }
    pub async fn tracks(&self, uri: &str) -> Result<Vec<Song>> {
        let kind = uri.split(':').nth(1).context("Invalid Spotify URI")?;
        if kind == "track" {
            let data = self.query("queryTrack", json!({"uri":uri})).await?;
            let track = &data["trackUnion"];
            ensure!(track["uri"] == uri, "Unexpected Spotify track");
            return Ok(vec![track_row(track, &track["albumOfTrack"])?]);
        }
        let mut out = Vec::new();
        let mut offset = 0usize;
        let mut total = None;
        let mut pages = HashSet::new();
        loop {
            let vars = json!({"uri":uri,"offset":offset,"limit":100});
            let (operation, root, content) = match kind {
                "playlist" => ("queryPlaylist", "playlistV2", "content"),
                "album" => ("queryAlbum", "albumUnion", "tracksV2"),
                _ => bail!("Unsupported Spotify collection"),
            };
            let data = self.query(operation, vars).await?;
            let list = &data[root];
            ensure!(
                list["uri"] == uri || list["id"] == uri.rsplit(':').next().unwrap_or_default(),
                "Unexpected Spotify collection"
            );
            let page = &list[content];
            let n = page["totalCount"]
                .as_u64()
                .context("Missing Spotify total")? as usize;
            ensure!(
                *total.get_or_insert(n) == n,
                "Spotify collection changed during lookup"
            );
            let rows = page["items"].as_array().context("Missing Spotify items")?;
            let next = next_offset(offset, rows.len(), n, &page["pagingInfo"]["nextOffset"])?;
            let mut ids = Vec::new();
            for (i, row) in rows.iter().enumerate() {
                let mut song = if kind == "album" {
                    track_row(&row["track"], list)?
                } else {
                    let entity = &row["itemV3"]["data"];
                    if !entity["uri"]
                        .as_str()
                        .is_some_and(|uri| uri.starts_with("spotify:track:"))
                    {
                        ensure!(
                            row.get("itemV3").is_some(),
                            "Unexpected Spotify playlist row"
                        );
                        continue;
                    }
                    playlist_track(entity)?
                };
                ids.push(song.url.clone());
                song.fields
                    .insert("list_position".into(), json!(offset + i + 1));
                song.fields.insert("list_length".into(), json!(n));
                song.fields.insert("list_name".into(), list["name"].clone());
                if kind == "playlist" {
                    for (key, v) in [
                        ("list_author", &list["ownerV2"]["data"]["name"]),
                        (
                            "list_cover_url",
                            &list["images"]["items"][0]["sources"][0]["url"],
                        ),
                    ] {
                        if v.is_string() {
                            song.fields.insert(key.into(), v.clone());
                        }
                    }
                }
                song.fields.insert(
                    "list_url".into(),
                    json!(format!(
                        "https://open.spotify.com/{kind}/{}",
                        uri.rsplit(':').next().unwrap_or_default()
                    )),
                );
                out.push(song);
            }
            ensure!(ids.is_empty() || pages.insert(ids), "Repeated Spotify page");
            let Some(start) = next else { break };
            offset = start;
        }
        Ok(out)
    }

    pub async fn collections(&self, uri: &str) -> Result<Vec<String>> {
        let mut result = Vec::new();
        if uri.starts_with("spotify:user:") {
            loop {
                let offset = result.len();
                let data=self.query(if offset==0 {"queryUser"} else {"queryUserPagination"},
                    json!({"uri":uri,"publicPlaylistsV2Offset":offset,"publicPlaylistsV2Limit":50})).await?;
                let list = &data["user"]["publicPlaylistsV2"];
                let items = list["items"].as_array().context("Missing user playlists")?;
                for row in items {
                    let uri = row["_uri"].as_str().context("Missing playlist URI")?;
                    ensure!(!result.iter().any(|s| s == uri), "Repeated user playlist");
                    result.push(uri.to_owned());
                }
                if result.len()
                    >= list["totalCount"]
                        .as_u64()
                        .context("Missing playlist total")? as usize
                {
                    break;
                }
                ensure!(!items.is_empty(), "Incomplete Spotify user page");
            }
        } else {
            let data = self
                .query("queryArtist", json!({"uri":uri,"offset":0,"limit":50}))
                .await?;
            let discography = &data["artistUnion"]["discography"];
            ensure!(discography.is_object(), "Artist unavailable");
            for group in ["albums", "singles", "compilations"] {
                for release in discography[group]["items"].as_array().into_iter().flatten() {
                    for row in release["releases"]["items"]
                        .as_array()
                        .into_iter()
                        .flatten()
                    {
                        if let Some(uri) = row["uri"].as_str()
                            && !result.iter().any(|s| s == uri)
                        {
                            result.push(uri.to_owned());
                        }
                    }
                }
            }
        }
        Ok(result)
    }
}

fn next_offset(offset: usize, len: usize, total: usize, next: &Value) -> Result<Option<usize>> {
    let end = offset + len;
    ensure!(
        end <= total && (end == total || len > 0),
        "Incomplete Spotify collection"
    );
    if end == total {
        return Ok(None);
    }
    ensure!(
        next.as_u64() == Some(end as u64),
        "Missing or repeated Spotify page"
    );
    Ok(Some(end))
}

fn playlist_track(entity: &Value) -> Result<Song> {
    let identity = &entity["identityTrait"];
    let album = &identity["contentHierarchyParent"];
    let info = &entity["consumptionExperienceTrait"];
    let row = json!({"uri":entity["uri"],"name":identity["name"],"artists":identity["contributors"],
        "contentRatingV2":{"labels":info["contentRatings"]},"duration":info["duration"]});
    track_row(
        &row,
        &json!({"name":album["identityTrait"]["name"],"uri":album["uri"],
        "coverArt":entity["visualIdentityTrait"]["squareCoverImage"]["image"]["data"]}),
    )
}

fn track_row(row: &Value, album: &Value) -> Result<Song> {
    let id = row["uri"]
        .as_str()
        .and_then(|u| u.strip_prefix("spotify:track:"))
        .or_else(|| row["id"].as_str())
        .context("Missing track ID")?;
    let url = web::track_url(id);
    crate::catalog::track_id(&url)?;
    let artists = ["artists", "firstArtist", "otherArtists"]
        .iter()
        .flat_map(|key| row[*key]["items"].as_array().into_iter().flatten())
        .filter_map(|a| a["profile"]["name"].as_str().or_else(|| a["name"].as_str()))
        .map(str::to_owned)
        .collect();
    let explicit = row["contentRatingV2"]["labels"]
        .as_array()
        .is_some_and(|labels| {
            labels
                .iter()
                .any(|v| v == "EXPLICIT" || v == "CONTENT_RATING_EXPLICIT")
        });
    let mut fields = std::collections::BTreeMap::new();
    for (key, value) in [
        ("album_name", &album["name"]),
        (
            "album_artist",
            &album["artists"]["items"][0]["profile"]["name"],
        ),
        ("cover_url", &album["coverArt"]["sources"][0]["url"]),
        ("track_number", &row["trackNumber"]),
        ("disc_number", &row["discNumber"]),
        ("tracks_count", &album["tracksV2"]["totalCount"]),
    ] {
        if !value.is_null() {
            fields.insert(key.into(), value.clone());
        }
    }
    if let Some(id) = album["uri"]
        .as_str()
        .and_then(|v| v.strip_prefix("spotify:album:"))
    {
        fields.insert("album_id".into(), json!(id));
    }
    if let Some(kind) = album["type"].as_str() {
        fields.insert("album_type".into(), json!(kind.to_lowercase()));
    }
    if let Some(date) = album["date"]["isoString"].as_str() {
        fields.insert("date".into(), json!(date.split('T').next()));
        fields.insert(
            "year".into(),
            json!(date.get(..4).and_then(|y| y.parse::<u32>().ok())),
        );
    }
    if let (Some(y), Some(m), Some(d)) = (
        album["date"]["year"].as_u64(),
        album["date"]["month"].as_u64(),
        album["date"]["day"].as_u64(),
    ) {
        fields.insert("year".into(), json!(y));
        fields.insert("date".into(), json!(format!("{y:04}-{m:02}-{d:02}")));
    }
    if let Some(seconds) = row["duration"]["seconds"].as_u64().or_else(|| {
        row["duration"]["totalMilliseconds"]
            .as_u64()
            .map(|ms| ms / 1000)
    }) {
        fields.insert("duration".into(), json!(seconds));
    }
    Ok(Song {
        name: row["name"]
            .as_str()
            .context("Missing track title")?
            .to_owned(),
        artists,
        explicit,
        url,
        fields,
    })
}

#[tokio::test]
#[ignore = "live public metadata only"]
async fn live_guest_playlist() -> Result<()> {
    let access = super::Access {
        token: None,
        ..Default::default()
    };
    let rows = access
        .load(
            "https://open.spotify.com/playlist/37i9dQZF1DX4sWSpwq3LiO",
            false,
        )
        .await?;
    assert!(rows.len() > 100);
    assert_eq!(rows[0].fields["list_length"], rows.len());
    assert!(!rows[0].artists.is_empty());
    println!("{} rows", rows.len());
    Ok(())
}

#[tokio::test]
#[ignore = "live Spotify public metadata"]
async fn live_guest_search() -> Result<()> {
    let g = Guest::new("", 2).await?;
    for kind in ["album", "track", "artist", "playlist"] {
        let ids = g.search(kind, "new light", 1).await?;
        assert!(!ids.is_empty(), "{kind}");
        if matches!(kind, "album" | "track") {
            let rows = g.tracks(&ids[0]).await?;
            assert!(!rows[0].artists.is_empty());
            println!("{kind} {:?}", rows[0].fields.keys());
        }
    }
    Ok(())
}

#[test]
fn page_boundaries() {
    assert_eq!(next_offset(0, 100, 125, &json!(100)).unwrap(), Some(100));
    assert_eq!(next_offset(100, 25, 125, &Value::Null).unwrap(), None);
    for next in [json!(0), json!(101), Value::Null] {
        assert!(next_offset(0, 100, 125, &next).is_err());
    }
    assert!(next_offset(100, 0, 125, &json!(100)).is_err());
    assert!(next_offset(100, 26, 125, &Value::Null).is_err());
}
#[test]
fn playlist_metadata() {
    let song=playlist_track(&json!({"uri":"spotify:track:3n3Ppam7vgaVa1iaRUc9Lp","identityTrait":{"name":"Example","contributors":{"items":[{"name":"First"},{"name":"Second"}]},"contentHierarchyParent":{"uri":"spotify:album:3n3Ppam7vgaVa1iaRUc9Lp","identityTrait":{"name":"Record"}}},"consumptionExperienceTrait":{"contentRatings":["CONTENT_RATING_EXPLICIT"],"duration":{"seconds":200}}})).unwrap();
    assert!(song.explicit);
    assert_eq!(song.artists, ["First", "Second"]);
    assert_eq!(song.fields["album_name"], "Record");
    assert_eq!(song.fields["duration"], 200);
}
