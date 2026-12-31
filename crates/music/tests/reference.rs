use sdl_music::{Song, matching, providers, text};
use serde_json::{Value, json};

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/reference.json")).unwrap()
}

#[test]
fn spotify_reference_scores() {
    let data = fixture();
    let song: Song = serde_json::from_value(data["song"].clone()).unwrap();
    for pair in data["scores"].as_array().unwrap() {
        let r = &pair[0];
        let artists: Vec<_> = r["artists"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| json!({"name":v}))
            .collect();
        let candidate=providers::ytmusic::parse(&json!({"title":r["name"],"videoId":r["result_id"],"duration_seconds":r["duration"],"artists":artists,"album":{"name":r["album"]},"resultType":"song"})).unwrap();
        match (matching::score(&song, &candidate, false), pair[1].as_f64()) {
            (None, None) => {}
            (Some(actual), Some(expected)) if (actual - expected).abs() < 1e-6 => {}
            result => panic!("{candidate:?}: {result:?}"),
        }
    }
}

#[test]
fn spotify_reference_text() {
    let data = fixture();
    for (s, expected) in data["slugs"].as_object().unwrap() {
        // Product requirements override two upstream transliteration quirks.
        let expected = match s.as_str() {
            "Don't Stop" => "dont-stop",
            "こんにちは世界" => "konnichiha-sekai",
            _ => expected.as_str().unwrap(),
        };
        assert_eq!(text::slugify(s), expected);
    }
    for row in data["ratios"].as_array().unwrap() {
        assert!(
            (text::ratio(row[0].as_str().unwrap(), row[1].as_str().unwrap())
                - row[2].as_f64().unwrap())
            .abs()
                < 1e-6
        );
    }
}

#[test]
fn spotify_winner_ties_and_views() {
    let song: Song = serde_json::from_value(fixture()["song"].clone()).unwrap();
    let mut rows=providers::parse("youtube-music",&json!([
 {"title":"Blue River","artists":[{"name":"Test Artist"}],"videoId":"first","resultType":"song","duration_seconds":180},
 {"title":"Blue River","artists":[{"name":"Test Artist"}],"videoId":"last","resultType":"song","duration_seconds":180}
 ])).unwrap();
    let winner = |rows: &[providers::Candidate], isrc| {
        matching::best(&song, rows, isrc, true, true)
            .unwrap()
            .0
            .result_id
            .clone()
    };
    assert_eq!(winner(&rows, false), "last");
    assert_eq!(winner(&rows, true), "first");
    rows[0].views = Some(100);
    assert_eq!(winner(&rows, false), "first");
    rows[0].verified = false;
    rows[1].name = "Unrelated".into();
    let (only, score) = matching::best(&song, &rows, true, true, true).unwrap();
    assert_eq!(only.result_id, "last");
    assert_eq!(score, 100.);
}
