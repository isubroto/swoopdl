use sdl_music::{Options, Saved, Song, lyrics, matching, providers, sync, text};
use std::time::Duration;

#[test]
fn spotify_catalog_layout() {
    let song = Song {
        fields: Default::default(),
        name: "A: B?".into(),
        artists: vec!["First".into(), "Second".into()],
        url: sdl_music::spotify::web::track_url("3n3Ppam7vgaVa1iaRUc9Lp"),
        explicit: false,
    };
    let opts = Options::default();
    assert_eq!(opts.threads, 4);
    assert_eq!(opts.audio_providers, ["youtube-music"]);
    assert!(
        opts.audio_providers
            .iter()
            .all(|id| providers::NAMES.contains(id))
    );
    assert_eq!(opts.lyrics_providers, lyrics::NAMES);
    assert_eq!(text::filename(&song, &opts), "First, Second - A- B.mp3");
    assert_eq!(text::slugify(" A... b! "), "a-b!");
    assert_eq!(text::ratio("abc", "ab"), 80.0);
    assert_eq!(matching::similarity(&song, &song), 100.0);
    let rows = vec![song.clone(), song];
    let saved: Saved = serde_json::from_value(serde_json::json!(rows)).unwrap();
    assert_eq!(saved.0, rows);
    assert_eq!(sync::additions(&[], &rows).len(), 2);
    assert!(sync::additions(&rows, &rows).is_empty());
    assert_eq!(
        lyrics::synced::render(&[(Duration::from_millis(61025), "line")]),
        "[01:01.02]line"
    );
}

#[test]
fn spotify_filename_fields_and_utf8_limits() {
    let mut song:Song=serde_json::from_value(serde_json::json!({
 "name":"Café","artists":["A"],"explicit":false,"url":"https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp",
 "track_number":2,"album_name":"Album","list_position":5,"list_length":120
 })).unwrap();
    let opts = Options {
        output: "{list-position} {album} {track-number} {title}.{output-ext}".into(),
        restrict: true,
        ..Default::default()
    };
    assert_eq!(text::filename(&song, &opts), "005_Album_02_Cafe.mp3");
    let nested = Options {
        output: r"{artist}\{album}/{title}.{output-ext}".into(),
        ..opts
    };
    song.artists[0] = r"A/B\C".into();
    assert_eq!(text::filename(&song, &nested), "ABC/Album/Cafe.mp3");
    song.name = "夜".repeat(200);
    let name = text::filename(&song, &Options::default());
    assert!(name.len() <= 255 && name.ends_with(".mp3"));
}

#[test]
fn playlist_numbering_and_track_cover() {
    let song:Song=serde_json::from_value(serde_json::json!({"name":"Test","artists":["A"],"explicit":false,"url":"https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp","list_position":2,"list_length":5,"list_name":"Set","list_author":"DJ","list_cover_url":"list","cover_url":"track"})).unwrap();
    for retain in [false, true] {
        let mut rows = [song.clone()];
        sdl_music::catalog::number_playlist(&mut rows, retain);
        let f = &rows[0].fields;
        assert_eq!(f["track_number"], 2);
        assert_eq!(f["tracks_count"], 5);
        assert_eq!(f["disc_number"], 1);
        assert_eq!(f["album_artist"], "DJ");
        assert_eq!(f["album_name"], "Set");
        assert_eq!(f["cover_url"], if retain { "track" } else { "list" });
    }
}
#[test]
fn max_filename_length_preserves_utf8_extension() {
    let song:Song=serde_json::from_value(serde_json::json!({"name":"Café Café Café","artists":["A"],"explicit":false,"url":"https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp"})).unwrap();
    let mut opts = Options {
        max_filename_length: 13,
        ..Default::default()
    };
    let name = text::filename(&song, &opts);
    assert!(name.len() <= 13 && name.ends_with(".mp3"));
    opts.ascii = true;
    assert!(text::filename(&song, &opts).is_ascii());
}
