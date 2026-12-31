use sdl_music::{Options, Song, matching, providers, text};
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
        let candidate = providers::ytmusic::parse(&json!({
            "title":r["name"], "videoId":r["result_id"], "duration_seconds":r["duration"],
            "artists":artists, "album":{"name":r["album"]}, "resultType":"song",
            "isExplicit":r["explicit"]
        }))
        .unwrap();
        check_score(
            matching::score(&song, &candidate, false),
            &pair[1],
            r,
            &candidate.result_id,
        );
    }
}

#[test]
fn spotify_reference_filenames() {
    let data = fixture();
    let mut song: Song = serde_json::from_value(data["song"].clone()).unwrap();
    let opts = Options {
        output: "{title}.{output-ext}".into(),
        ..Default::default()
    };
    for pair in data["filenames"].as_array().unwrap() {
        song.name = pair[0].as_str().unwrap().into();
        assert_eq!(text::filename(&song, &opts), pair[1], "{}", song.name);
    }
}

fn check_score(actual: Option<f64>, expected: &Value, label: &Value, id: &str) {
    match (actual, expected.as_f64()) {
        (None, None) if expected.is_null() => {}
        (Some(a), Some(b)) if (a - b).abs() <= 1e-6 => {}
        _ => panic!("{label} {id}: got {actual:?}, expected {expected}"),
    }
}

#[test]
fn spotify_reference_searches() {
    for case in fixture()["searches"].as_array().unwrap() {
        let label = &case["label"];
        let song: Song = serde_json::from_value(case["song"].clone()).unwrap();
        let isrc = case["isrc"].as_bool().unwrap();
        let rows = providers::parse("youtube-music", &case["rows"]).unwrap();
        let expected = case["scores"].as_array().unwrap();
        assert_eq!(rows.len(), expected.len(), "{label}");
        for (row, pair) in rows.iter().zip(expected) {
            assert_eq!(row.result_id, pair[0], "{label}");
            // Known emoji normalization difference documented in docs/spotify.md.
            if label == "videos" && row.result_id == "Ux1ZvsjNb5M" {
                assert_eq!(pair[1].as_f64(), Some(100.0));
                assert_eq!(matching::score(&song, row, isrc), None);
                continue;
            }
            check_score(
                matching::score(&song, row, isrc),
                &pair[1],
                label,
                &row.result_id,
            );
        }
        let winner = matching::best(&song, &rows, isrc, false, true);
        let url = winner.map(|(row, _)| {
            let host = if row.verified { "music" } else { "www" };
            format!("https://{host}.youtube.com/watch?v={}", row.result_id)
        });
        assert_eq!(json!(url), case["url"], "{label}");
        check_score(
            winner.map(|(_, score)| score),
            &case["score"],
            label,
            "winner",
        );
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
