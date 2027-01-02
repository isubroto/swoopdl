//! Replay search responses through the same provider selection and ranking as music match.
use sdl_music::{
    Song,
    matching::{Match, SearchOptions, find_using},
    providers::{ProviderFuture, SearchBackend},
};
use serde_json::{Value, json};
use std::sync::Mutex;

#[derive(Default)]
struct Replay(Mutex<Vec<String>>);

fn fixture(name: &str) -> Value {
    let text = match name {
        "youtube" => include_str!("fixtures/providers/youtube.json"),
        "soundcloud" => include_str!("fixtures/providers/soundcloud.json"),
        "bandcamp" => include_str!("fixtures/providers/bandcamp.json"),
        "piped" => include_str!("fixtures/providers/piped.json"),
        "sliderkz" => include_str!("fixtures/providers/sliderkz.json"),
        _ => panic!("Unexpected fixture"),
    };
    serde_json::from_str(text).unwrap()
}
impl SearchBackend for Replay {
    fn flat(&self, request: String) -> ProviderFuture<'_, Value> {
        self.0.lock().unwrap().push(request.clone());
        Box::pin(async move {
            match request.split_once(':').unwrap().0 {
                "ytsearch10" => Ok(fixture("youtube")),
                "scsearch20" => Ok(fixture("soundcloud")),
                _ => panic!("Unexpected search"),
            }
        })
    }
    fn get(&self, url: url::Url) -> ProviderFuture<'_, Value> {
        self.0.lock().unwrap().push(url.to_string());
        Box::pin(async move {
            match (url.host_str().unwrap(), url.path()) {
                ("api.piped.private.coffee", "/search") => Ok(fixture("piped")),
                ("hayqbhgr.slider.kz", "/vk_auth.php") => Ok(fixture("sliderkz")),
                ("bandcamp.com", "/api/fuzzysearch/2/app_autocomplete") => Ok(fixture("bandcamp")),
                ("bandcamp.com", "/api/mobile/25/tralbum_details") => {
                    assert_eq!(
                        url.query().unwrap(),
                        "band_id=1150058869&tralbum_id=2207313462&tralbum_type=t"
                    );
                    Ok(fixture("bandcamp")["detail"].take())
                }
                _ => panic!("Unexpected endpoint {url}"),
            }
        })
    }
}

fn song() -> Song {
    serde_json::from_value(json!({"name":"Blue River","artists":["Test Artist"],"duration":180,"explicit":false,"url":"https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp","isrc":"USABC1234567"})).unwrap()
}

async fn replay(backend: &Replay, name: &str) -> Match {
    let options = SearchOptions {
        dont_filter_results: true,
        ..Default::default()
    };
    find_using(&song(), &[name.into()], &options, backend)
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn youtube() {
    let backend = Replay::default();
    let hit = replay(&backend, "youtube").await;
    assert_eq!(hit.url, "https://www.youtube.com/watch?v=AzL10r8AeQ8");
    assert_eq!(hit.candidate.views, Some(517856));
    assert_eq!(
        *backend.0.lock().unwrap(),
        ["ytsearch10:test artist - blue river"]
    );
}
#[tokio::test]
async fn soundcloud() {
    let backend = Replay::default();
    let hit = replay(&backend, "soundcloud").await;
    assert_eq!(
        hit.url,
        "https://soundcloud.com/nasa/sounds-of-earths-magnetic-drum-in-space"
    );
    assert_eq!(hit.candidate.duration, 6.598);
    assert_eq!(
        *backend.0.lock().unwrap(),
        [
            "scsearch20:test artist - blue river",
            "scsearch20:blue river"
        ]
    );
}
#[tokio::test]
async fn bandcamp() {
    let backend = Replay::default();
    let hit = replay(&backend, "bandcamp").await;
    assert_eq!(
        hit.url,
        "https://enchantments.bandcamp.com/track/field-recording"
    );
    assert_eq!(hit.candidate.duration, 84.3304);
    assert_eq!(backend.0.lock().unwrap().len(), 2);
}
#[tokio::test]
async fn piped() {
    let backend = Replay::default();
    let hit = replay(&backend, "piped").await;
    assert!(hit.candidate.verified);
    assert_eq!(hit.url, "https://www.youtube.com/watch?v=YiDWK3z9Gz0");
    assert!(backend.0.lock().unwrap()[0].ends_with("q=USABC1234567&filter=music_songs"));
    let options = SearchOptions {
        search_query: Some("custom & #"),
        ..Default::default()
    };
    find_using(&song(), &["piped".into()], &options, &backend)
        .await
        .unwrap();
    let requests = backend.0.lock().unwrap();
    let last = url::Url::parse(requests.last().unwrap()).unwrap();
    let pairs = last.query_pairs().collect::<Vec<_>>();
    assert_eq!(pairs.len(), 2);
    assert_eq!(pairs[0].1, "Test Artist - Blue Rivercustom & #");
    assert_eq!(pairs[1].1, "music_videos");
}
#[tokio::test]
async fn sliderkz() {
    let backend = Replay::default();
    let hit = find_using(&song(), &["sliderkz".into()], &Default::default(), &backend)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(hit.url, "https://hayqbhgr.slider.kz/audio/test.mp3");
    assert_eq!(hit.candidate.result_id, "42");
}
#[tokio::test]
async fn verified_only_and_failure_fallback() {
    let backend = Replay::default();
    let options = SearchOptions {
        only_verified_results: true,
        dont_filter_results: true,
        ..Default::default()
    };
    let result = find_using(
        &song(),
        &["youtube".into(), "piped".into()],
        &options,
        &backend,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(result.candidate.source, "piped");
    struct Offline;
    impl SearchBackend for Offline {
        fn get(&self, _: url::Url) -> ProviderFuture<'_, Value> {
            Box::pin(async { Ok(fixture("sliderkz")) })
        }
    }
    let result = find_using(
        &song(),
        &["youtube".into(), "sliderkz".into()],
        &Default::default(),
        &Offline,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(result.candidate.source, "sliderkz");
}

#[tokio::test]
async fn piped_can_keep_song_when_video_pass_fails() {
    struct SongsOnly(Mutex<Vec<String>>);
    impl SearchBackend for SongsOnly {
        fn get(&self, url: url::Url) -> ProviderFuture<'_, Value> {
            self.0.lock().unwrap().push(url.to_string());
            Box::pin(async move {
                if !url.query().unwrap().ends_with("filter=music_songs")
                    || url.query().unwrap().contains("USABC1234567")
                {
                    anyhow::bail!("Service unavailable");
                }
                Ok(
                    json!({"items":[{"type":"stream","title":"Blue River 2025","uploaderName":"Test Art","url":"/watch?v=blue","duration":185}]}),
                )
            })
        }
    }
    let backend = SongsOnly(Mutex::default());
    let hit = find_using(&song(), &["piped".into()], &Default::default(), &backend)
        .await
        .unwrap()
        .unwrap();
    assert!(hit.score < 80.0, "A strong song match skips the video pass");
    let requests = backend.0.lock().unwrap();
    assert_eq!(requests.len(), 4);
    assert!(requests[3].ends_with("filter=videos"));
    assert!(requests[2].ends_with("filter=music_videos"));
    assert_eq!(hit.url, "https://www.youtube.com/watch?v=blue");
}

#[tokio::test]
async fn piped_video_fallback_respects_verification() {
    struct VideosOnly;
    impl SearchBackend for VideosOnly {
        fn get(&self, url: url::Url) -> ProviderFuture<'_, Value> {
            Box::pin(async move {
                if !url.query().unwrap().ends_with("filter=videos") {
                    anyhow::bail!("Service unavailable");
                }
                Ok(
                    json!({"items":[{"type":"stream","title":"Blue River","uploaderName":"Test Artist","url":"/watch?v=video","duration":180}]}),
                )
            })
        }
    }
    let providers = ["piped".into()];
    let hit = find_using(&song(), &providers, &Default::default(), &VideosOnly)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(hit.url, "https://www.youtube.com/watch?v=video");
    assert!(!hit.candidate.verified);
    let verified = SearchOptions {
        only_verified_results: true,
        ..Default::default()
    };
    let error = find_using(&song(), &providers, &verified, &VideosOnly)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("piped search failed"));
}
