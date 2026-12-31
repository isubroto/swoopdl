use super::*;
use crate::{query::resource, spotify::official::collect};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use url::Url;
const TRACK: &str = include_str!("../tests/fixtures/track.json");

async fn server(responses: Vec<(u16, String)>) -> Url {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let url = Url::parse(&format!("{base}/items")).unwrap();
    tokio::spawn(async move {
        for (code, body) in responses {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0; 4096];
            let _ = socket.read(&mut buf).await.unwrap();
            if code == 0 {
                tokio::time::sleep(Duration::from_secs(3)).await;
                return;
            }
            let body = body.replace("$base", &base);
            let msg = format!(
                "HTTP/1.1 {code} Test\r\nConnection: close\r\nRetry-After: 0\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(msg.as_bytes()).await.unwrap();
        }
    });
    url
}

#[test]
fn spotify_inputs() {
    let link = "https://open.spotify.com/intl-fr/album/3n3Ppam7vgaVa1iaRUc9Lp?si=x";
    assert_eq!(
        resource(link).unwrap(),
        "albums/3n3Ppam7vgaVa1iaRUc9Lp/tracks"
    );
    assert!(!recognizes(&link.replace(".com/", ".com.evil/")));
    assert!(!recognizes(&link.replace("album", "episode")));
    assert!(!recognizes("https://open.spotify.com/playlist/a"));
}

#[test]
fn spotify_large_export_and_empty_selection() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.json");
    assert!(save(&path, &[]).is_err());
    assert!(!path.exists());
    let track = Track {
        fields: Default::default(),
        name: "桜".repeat(128),
        artists: vec!["A".into()],
        url: "https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp".into(),
        explicit: false,
    };
    let rows = vec![track; 20_000];
    save(&path, &rows).unwrap();
    assert!(path.metadata().unwrap().len() > 10_000_000);
    assert_eq!(
        serde_json::from_slice::<Vec<Track>>(&std::fs::read(path).unwrap()).unwrap(),
        rows
    );
}

#[tokio::test]
async fn spotify_export() {
    let first = format!(
        r#"{{"items":[{{"item":{TRACK}}},{{"item":null}}],"next":"$base/items?offset=2"}}"#
    );
    let last = format!(
        r#"{{"items":[{{"track":{TRACK}}},{}],"next":null}}"#,
        TRACK.replace("false", "true")
    );
    let url = server(vec![(429, String::new()), (200, first), (200, last)]).await;
    let tracks = collect(url, "test", true).await.unwrap();
    assert_eq!(tracks.len(), 2);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("songs.json");
    save(&path, &tracks).unwrap();
    assert!(save(&path, &tracks[..1]).is_err());
    assert_eq!(
        serde_json::from_slice::<Vec<Track>>(&std::fs::read(path).unwrap()).unwrap(),
        tracks
    );
    let list = dir.path().join("songs.m3u8");
    save(&list, &tracks).unwrap();
    assert_eq!(
        std::fs::read_to_string(list).unwrap(),
        format!(
            "#EXTM3U\n{}",
            "#EXTINF:-1,A - One Two\nhttps://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp\n"
                .repeat(2)
        )
    );
}

#[tokio::test]
async fn spotify_failure() {
    for reply in [
        (401, ""),
        (200, "{"),
        (200, r#"{"items":[],"next":"https://example.org/items"}"#),
        (200, r#"{"items":[],"next":"$base/items"}"#),
    ] {
        let url = server(vec![(reply.0, reply.1.into())]).await;
        let err = collect(url, "secret", false).await.unwrap_err();
        assert!(!err.to_string().contains("secret"));
    }
    let url = server(vec![(0, String::new())]).await;
    assert!(
        tokio::time::timeout(Duration::from_millis(100), collect(url, "test", false))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn spotify_album_detail_and_replace() {
    let mut detail: serde_json::Value = serde_json::from_str(TRACK).unwrap();
    detail["album"] =
        serde_json::json!({"name":"Album","release_date":"2025-02-01","images":[{"url":"cover"}]});
    detail["external_ids"] = serde_json::json!({"isrc":"TEST"});
    let mut url = server(vec![
        (200, format!(r#"{{"items":[{TRACK}]}}"#)),
        (200, detail.to_string()),
    ])
    .await;
    url.set_path("/v1/albums/test/tracks");
    let tracks = collect(url, "test", false).await.unwrap();
    let fields = &tracks[0].fields;
    for (key, value) in [
        ("album_name", "Album"),
        ("date", "2025-02-01"),
        ("cover_url", "cover"),
        ("isrc", "TEST"),
    ] {
        assert_eq!(fields[key], value);
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("export.json");
    std::fs::write(&path, "original").unwrap();
    assert!(pipeline::replace_export(&path, &[]).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "original");
    pipeline::replace_export(&path, &tracks).unwrap();
    assert_eq!(catalog::read(&path).unwrap(), tracks);
}

#[tokio::test]
async fn spotify_library_search_and_artist() {
    for (path, body) in [
        (
            "/v1/me/tracks",
            format!(r#"{{"items":[{{"track":{TRACK}}}]}}"#),
        ),
        (
            "/v1/search",
            format!(r#"{{"tracks":{{"items":[{TRACK}]}}}}"#),
        ),
    ] {
        let mut url = server(vec![(200, body)]).await;
        url.set_path(path);
        assert_eq!(collect(url, "test", false).await.unwrap().len(), 1);
    }
    let mut url = server(vec![
        (
            200,
            r#"{"items":[{"id":"3n3Ppam7vgaVa1iaRUc9Lp"},{"id":"3n3Ppam7vgaVa1iaRUc9Lp"}]}"#.into(),
        ),
        (200, format!(r#"{{"items":[{TRACK}]}}"#)),
        (200, TRACK.into()),
    ])
    .await;
    url.set_path("/v1/artists/test/albums");
    assert_eq!(collect(url, "test", false).await.unwrap().len(), 1);
    assert!(spotify::public_lookup("saved", false).await.is_err());
    assert!(spotify::public_lookup("local.spotdl", false).await.is_err());
}

#[tokio::test]
async fn spotify_owned_and_followed_playlists() {
    for scope in ["owned", "saved"] {
        let playlists = serde_json::json!({"items":[{"id":"3n3Ppam7vgaVa1iaRUc9Lp","owner":{"id":"me"}},{"id":"1111111111111111111111","owner":{"id":"other"}}],"next":null});
        let base = server(vec![
            (200, r#"{"id":"me"}"#.into()),
            (200, playlists.to_string()),
            (
                200,
                format!(r#"{{"items":[{{"track":{TRACK}}}],"next":null}}"#),
            ),
        ])
        .await;
        let url = base.join(&format!("/v1/me/playlists#{scope}")).unwrap();
        assert_eq!(collect(url, "test", false).await.unwrap().len(), 1);
    }
}
