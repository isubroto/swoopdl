use sdl_music::{
    Song,
    matching::{SearchOptions, find_with},
    providers::{self, Candidate, Filter, ProviderFuture, SearchProvider, ytmusic},
};
use serde_json::{Value, json};
use std::sync::Mutex;

#[derive(Default)]
struct Replay {
    isrc: Vec<Candidate>,
    songs: Vec<Candidate>,
    videos: Vec<Candidate>,
    requests: Mutex<Vec<(String, Filter)>>,
    views: Mutex<Vec<String>>,
}

impl SearchProvider for Replay {
    fn watch_url(&self, row: &Candidate) -> String {
        ytmusic::watch_url(row)
    }

    fn search<'a>(&'a self, query: &'a str, filter: Filter) -> ProviderFuture<'a, Vec<Candidate>> {
        self.requests.lock().unwrap().push((query.into(), filter));
        Box::pin(async move {
            Ok(match filter {
                Filter::Isrc => self.isrc.clone(),
                Filter::Songs => self.songs.clone(),
                Filter::Videos => self.videos.clone(),
            })
        })
    }

    fn views<'a>(&'a self, id: &'a str) -> ProviderFuture<'a, u64> {
        self.views.lock().unwrap().push(id.into());
        Box::pin(async move { Ok(if id == "first" { 100 } else { 0 }) })
    }
}

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/reference.json")).unwrap()
}

fn track() -> Song {
    serde_json::from_value(fixture()["searches"][3]["song"].clone()).unwrap()
}

fn row(id: &str, kind: &str) -> Candidate {
    ytmusic::parse(&json!({"title":"Blue River","videoId":id,"resultType":kind,
        "artists":[{"name":"Test Artist"},{"name":"Guest"}],"duration":"3:00"}))
    .unwrap()
}

#[tokio::test]
async fn recorded_flow_matches_spotdl() {
    let data = fixture();
    let cases = data["searches"].as_array().unwrap();
    let case = |label: &str| cases.iter().find(|c| c["label"] == label).unwrap();
    let rows = |label| providers::parse(ytmusic::NAME, &case(label)["rows"]).unwrap();
    let provider = Replay {
        isrc: rows("isrc"),
        songs: rows("songs"),
        videos: rows("videos"),
        ..Default::default()
    };
    let song = serde_json::from_value(case("videos")["song"].clone()).unwrap();
    let found = find_with(&song, &[&provider], &SearchOptions::default())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.url, case("videos")["url"]);
    assert!((found.score - case("videos")["score"].as_f64().unwrap()).abs() <= 1e-6);
    assert_eq!(
        *provider.requests.lock().unwrap(),
        [
            ("GB2LD2210007".into(), Filter::Isrc),
            ("abstrakt - nobody else".into(), Filter::Songs),
            ("abstrakt - nobody else".into(), Filter::Videos),
        ]
    );
    for label in ["equal views", "higher views", "isrc tie"] {
        let mut provider = Replay::default();
        if label == "isrc tie" {
            provider.isrc = rows(label);
        } else {
            provider.songs = rows(label);
        }
        let found = find_with(&track(), &[&provider], &SearchOptions::default())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(found.url, case(label)["url"]);
        assert!(provider.views.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn verified_isrc_precedes_unfiltered_search() {
    let mut only = row("only", "song");
    only.name = "Different title".into();
    let provider = Replay {
        isrc: vec![row("video", "video"), only],
        ..Default::default()
    };
    let options = SearchOptions {
        only_verified_results: true,
        dont_filter_results: true,
        ..Default::default()
    };
    let found = find_with(&track(), &[&provider], &options)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.candidate.result_id, "only");
    assert_eq!(provider.requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn isrc_overlap_before_first_normal_result() {
    let mut weak = row("repeat", "video");
    weak.name = "Unrelated".into();
    let provider = Replay {
        isrc: vec![weak.clone()],
        videos: vec![row("first", "video"), weak],
        ..Default::default()
    };
    let options = SearchOptions {
        dont_filter_results: true,
        ..Default::default()
    };
    let found = find_with(&track(), &[&provider], &options)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.candidate.result_id, "repeat");
    assert_eq!(
        provider.requests.lock().unwrap()[1].0,
        "test artist, guest - blue river"
    );
}

#[tokio::test]
async fn weak_song_competes_with_video_unless_verified_only() {
    let mut weak = row("weak", "song");
    weak.album = Some("XYZ".into());
    let provider = Replay {
        songs: vec![weak],
        videos: vec![row("better", "video")],
        ..Default::default()
    };
    for (verified, expected) in [(false, "better"), (true, "weak")] {
        let options = SearchOptions {
            only_verified_results: verified,
            ..Default::default()
        };
        let found = find_with(&track(), &[&provider], &options)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(found.candidate.result_id, expected);
    }
    assert!(provider.views.lock().unwrap().is_empty());
}

#[tokio::test]
async fn custom_query_skips_isrc_and_falls_back_in_order() {
    let empty = Replay::default();
    let provider = Replay {
        songs: vec![row("first", "song"), row("last", "song")],
        ..Default::default()
    };
    let unused = Replay::default();
    let options = SearchOptions {
        search_query: Some("{artists} / {title}?"),
        ..Default::default()
    };
    let found = find_with(&track(), &[&empty, &provider, &unused], &options)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.candidate.result_id, "first");
    assert_eq!(empty.requests.lock().unwrap().len(), 2);
    assert_eq!(
        *provider.requests.lock().unwrap(),
        [("Test Artist / Blue River?".into(), Filter::Songs)]
    );
    assert_eq!(*provider.views.lock().unwrap(), ["first", "last"]);
    assert!(unused.requests.lock().unwrap().is_empty());
}
