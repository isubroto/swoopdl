use sdl_music::{lyrics, providers, spotify::web};
use serde_json::json;

#[test]
fn spotify_supplied_provider_pages() {
    let rows=providers::parse("youtube-music",&json!([null,{"videoId":"test","title":"Title","duration":"1:03:05","artists":[{"name":"1,2\u{a0}Mio. Wiedergaben"},{"name":"Artist"}],"album":{"name":"Album"},"isExplicit":true,"resultType":"song"},{"videoId":"bad","artists":[]}])).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].artists, ["Artist"]);
    assert_eq!(rows[0].album.as_deref(), Some("Album"));
    assert_eq!(rows[0].explicit, Some(true));
    assert!(rows[0].verified);
    assert_eq!(rows[0].duration, 3785.0);
    let rows = providers::parse(
        "youtube",
        &json!({"entries":[null,{"id":"abc","title":"Video","view_count":20,"uploader":"Artist"}]}),
    )
    .unwrap();
    assert_eq!(rows[0].views, Some(20));
    assert_eq!(rows[0].duration, 0.0);
    let rows=providers::parse("soundcloud",&json!({"collection":[{"id":1,"user":{"username":"Artist","verified":true},"title":"Song","full_duration":2350},{"id":2,"user":{"username":"Other"},"title":"Clip","full_duration":1000,"media":{"transcodings":[{"url":"/preview/example"}]}}]})).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].duration, 2.35);
    assert!(rows[0].verified);
    let rows=providers::parse("bandcamp",&json!({"bandcamp_url":"https://example.org/track","title":"Test","tracks":[{"duration":6.5}],"band":{"name":"One, Two"},"album_title":"Album"})).unwrap();
    assert_eq!(rows[0].artists, ["One", "Two"]);
    let rows=providers::parse("piped",&json!({"filter":"music_songs","items":[{"type":"channel"},{"type":"stream","title":"Test","url":"/watch?v=abc&x=1","uploaderName":"Name","duration":12,"views":"42"}]})).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].views, Some(42));
    assert_eq!(rows[0].result_id, "abc");
    assert!(rows[0].verified);
    let rows = providers::parse(
        "sliderkz",
        &json!({"audios":{"":[{"tit_art":"Name","id":42,"duration":"23"}]}}),
    )
    .unwrap();
    assert_eq!(rows[0].duration, 23.0);
    assert!(providers::parse("bad", &json!([])).is_err());
    assert!(providers::parse("youtube", &json!({})).is_err());
}

#[test]
fn spotify_lyrics_fixtures() {
    for (name, source, expected) in [
        (
            "genius",
            "<div class='Lyrics__Container-a'><div class='LyricsHeader__Container-b'>Header</div>First<br/>Second</div><div class='Lyrics__Container-c'>Third</div>",
            "First\nSecond\nThird",
        ),
        (
            "genius",
            "<div class='lyrics'><b>A &amp; B</b><script>ignored</script></div>",
            "A & B",
        ),
        (
            "azlyrics",
            "<div>tiny</div><div>Longer<br>line</div><div class='other'>ignored unrelated copy</div>",
            "Longer\nline",
        ),
        (
            "musixmatch",
            "<p class='mxm-lyrics__content'>A</p><p class='mxm-lyrics__content'>B</p>",
            "A\nB",
        ),
        ("synced", r#"{"syncedLyrics":"[00:02.50]A"}"#, "[00:02.50]A"),
        (
            "synced",
            "\u{feff}[00:01]A\r\n[01:02.003]B",
            "[00:01]A\n[01:02.003]B",
        ),
    ] {
        assert_eq!(lyrics::extract(name, source).unwrap(), expected);
    }
    assert!(lyrics::extract("synced", "[03:99]bad").is_err());
    assert!(lyrics::extract("genius", "<html>no results</html>").is_err());
}

#[test]
fn spotify_web_embeds() {
    let id = "3n3Ppam7vgaVa1iaRUc9Lp";
    let html = |entity| {
        format!(
            "<script id='__NEXT_DATA__' type='application/json'>{}</script>",
            json!({"props":{"pageProps":{"state":{"data":{"entity":entity}}}}})
        )
    };
    let song = json!({"uri":format!("spotify:track:{id}"),"title":"Name","artists":[{"name":"A"}],"duration":2599,"isExplicit":true,"audioPreview":{"url":"ignore"}});
    let track = html(song.clone());
    let parsed = web::parse(&track, "track", id, false).unwrap();
    assert_eq!(parsed[0].artists, ["A"]);
    assert_eq!(parsed[0].fields["duration"], 2);
    assert!(web::parse(&track, "track", id, true).unwrap().is_empty());
    assert!(web::parse(&track, "track", "bad", false).is_err());
    assert!(web::parse("", "track", id, false).is_err());
    for kind in ["playlist", "album"] {
        let page = html(
            json!({"uri":format!("spotify:{kind}:{id}"),"title":"List","trackList":[song,{"uri":"spotify:episode:123"},{"uri":format!("spotify:track:{id}"),"title":"Second","subtitle":"Tyler, The Creator","isExplicit":false}]}),
        );
        let tracks = web::parse(&page, kind, id, true).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].fields["list_position"], 3);
        assert_eq!(tracks[0].artists, ["Tyler, The Creator"]);
    }
}
