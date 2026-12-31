pub const NAME: &str = "youtube-music";

use super::{Candidate, Filter, ProviderFuture, SearchProvider, duration, id, string};
use crate::Result;
use anyhow::{Context, ensure};
use serde_json::{Value, json};
use std::time::Duration;

const LIMIT: usize = 50;
const API: &str = "https://music.youtube.com/youtubei/v1";

pub struct YouTubeMusic;

pub fn watch_url(row: &Candidate) -> String {
    let host = if row.verified { "music" } else { "www" };
    format!("https://{host}.youtube.com/watch?v={}", row.result_id)
}

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(25))
        .build()?)
}

fn context() -> Value {
    let day = chrono::Utc::now().format("%Y%m%d").to_string();
    json!({"client":{"clientName":"WEB_REMIX","clientVersion":format!("1.{day}.01.00"),"hl":"de"},"user":{}})
}

fn search_body(query: &str, filter: Filter) -> Value {
    let mut body = json!({"context":context(), "query":query});
    // WEB_REMIX filters with ignore_spelling enabled. ISRC is an unfiltered lookup.
    match filter {
        Filter::Songs => body["params"] = json!("EgWKAQIIAUICCAFqDBAOEAoQAxAEEAkQBQ%3D%3D"),
        Filter::Videos => body["params"] = json!("EgWKAQIQAUICCAFqDBAOEAoQAxAEEAkQBQ%3D%3D"),
        Filter::Isrc => {}
    }
    body
}

async fn post(
    client: &reqwest::Client,
    endpoint: &str,
    body: &Value,
    token: Option<&str>,
) -> Result<Value> {
    let mut url = url::Url::parse(&format!("{API}/{endpoint}?alt=json"))?;
    if let Some(token) = token {
        url.query_pairs_mut()
            .append_pair("ctoken", token)
            .append_pair("continuation", token);
    }
    let mut response = client
        .post(url)
        .header("Origin", "https://music.youtube.com")
        .header("Content-Type", "application/json")
        .body(serde_json::to_vec(body)?)
        .send()
        .await?
        .error_for_status()?;
    ensure!(
        response.status().is_success(),
        "Unexpected YouTube Music redirect"
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            bytes.len() + chunk.len() <= 8 * 1024 * 1024,
            "YouTube Music response too large"
        );
        bytes.extend_from_slice(&chunk);
    }
    Ok(serde_json::from_slice(&bytes)?)
}

/// Fetch only public source metadata. Never follow media links in player responses.
pub(crate) async fn source_titles(id: &str, list: bool) -> Result<Vec<(String, String)>> {
    let client = client()?;
    if !list {
        let page = post(
            &client,
            "player",
            &json!({"context":context(),"videoId":id}),
            None,
        )
        .await?;
        let details = &page["videoDetails"];
        let artist = details["author"]
            .as_str()
            .context("Missing YouTube artist")?;
        let title = details["title"].as_str().context("Missing YouTube title")?;
        return Ok(vec![(id.to_owned(), format!("{artist} - {title}"))]);
    }
    let mut rows = vec![];
    let mut seen = std::collections::HashSet::new();
    let mut continuation = None::<String>;
    loop {
        let body = if let Some(token) = &continuation {
            json!({"context":context(),"continuation":token})
        } else {
            json!({"context":context(),"browseId":format!("VL{id}")})
        };
        let page = post(&client, "browse", &body, None).await?;
        let mut next = None;
        playlist_rows(&page, &mut rows, &mut next)?;
        let Some(token) = next else { break };
        ensure!(seen.insert(token.clone()), "Repeated YouTube playlist page");
        continuation = Some(token);
    }
    ensure!(!rows.is_empty(), "Empty YouTube playlist");
    Ok(rows)
}

fn playlist_rows(
    value: &Value,
    rows: &mut Vec<(String, String)>,
    next: &mut Option<String>,
) -> Result<()> {
    if let Some(item) = value.get("musicResponsiveListItemRenderer") {
        let video=item.pointer("/playlistItemData/videoId").or_else(||item.pointer("/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId")).and_then(Value::as_str).context("Unavailable YouTube playlist item")?;
        let column = |i: usize| {
            item["flexColumns"][i]
                .pointer("/musicResponsiveListItemFlexColumnRenderer/text/runs/0/text")
                .and_then(Value::as_str)
        };
        let title = column(0).context("Missing YouTube playlist title")?;
        let artist = column(1).unwrap_or_default();
        rows.push((video.to_owned(), format!("{artist} {title}")));
    } else if let Some(token) = value
        .pointer("/continuationItemRenderer/continuationEndpoint/continuationCommand/token")
        .or_else(|| value.pointer("/nextContinuationData/continuation"))
        .and_then(Value::as_str)
    {
        *next = Some(token.to_owned());
    } else if let Some(items) = value.as_array() {
        for v in items {
            playlist_rows(v, rows, next)?;
        }
    } else if let Some(map) = value.as_object() {
        for (key, v) in map {
            if !matches!(
                key.as_str(),
                "header"
                    | "background"
                    | "frameworkUpdates"
                    | "responseContext"
                    | "musicCarouselShelfRenderer"
            ) {
                playlist_rows(v, rows, next)?;
            }
        }
    }
    Ok(())
}

impl SearchProvider for YouTubeMusic {
    fn watch_url(&self, row: &Candidate) -> String {
        watch_url(row)
    }

    fn search<'a>(&'a self, query: &'a str, filter: Filter) -> ProviderFuture<'a, Vec<Candidate>> {
        Box::pin(async move {
            ensure!(!query.trim().is_empty(), "Missing YouTube Music query");
            let body = search_body(query, filter);
            search_pages(filter, |client, token| {
                let body = &body;
                async move { post(&client, "search", body, token.as_deref()).await }
            })
            .await
        })
    }

    fn views<'a>(&'a self, id: &'a str) -> ProviderFuture<'a, u64> {
        Box::pin(async move {
            ensure!(!id.trim().is_empty(), "Missing YouTube video ID");
            let body = json!({"context":context(),"videoId":id});
            let page = post(&client()?, "player", &body, None).await?;
            super::count(&page["videoDetails"]["viewCount"])
                .context("YouTube view count unavailable")
        })
    }
}

async fn search_pages<F, Fut>(filter: Filter, mut fetch: F) -> Result<Vec<Candidate>>
where
    F: FnMut(reqwest::Client, Option<String>) -> Fut,
    Fut: Future<Output = Result<Value>>,
{
    for _ in 0..3 {
        let client = client()?;
        let mut rows = Vec::new();
        let mut token = None;
        let mut seen = std::collections::HashSet::new();
        for _ in 0..LIMIT {
            let page = fetch(client.clone(), token).await?;
            let (items, next) = parse_page(&page, filter);
            rows.extend(items.into_iter().take(LIMIT - rows.len()));
            let Some(next) = next else { break };
            if rows.len() == LIMIT || filter == Filter::Isrc || !seen.insert(next.to_owned()) {
                break;
            }
            token = Some(next.to_owned());
        }
        if !rows.is_empty() {
            return Ok(rows);
        }
    }
    Ok(Vec::new())
}

fn parse_page(page: &Value, filter: Filter) -> (Vec<Candidate>, Option<&str>) {
    let root = page
        .pointer("/contents/tabbedSearchResultsRenderer/tabs/0/tabRenderer/content")
        .unwrap_or(&page["contents"]);
    let sections = root["sectionListRenderer"]["contents"]
        .as_array()
        .into_iter()
        .flatten();
    let shelves = sections
        .filter_map(|section| {
            section
                .get("musicShelfRenderer")
                .or_else(|| section.get("itemSectionRenderer"))
                .or_else(|| section.get("musicCardShelfRenderer"))
        })
        .chain(page.pointer("/continuationContents/musicShelfContinuation"));
    let mut rows = Vec::new();
    let mut next = None;
    for shelf in shelves {
        // Filtered responses can include a second shelf from another category.
        if shelf.get("subtitle").is_none()
            && let Some(category) = shelf.pointer("/title/runs/0/text").and_then(Value::as_str)
        {
            let category = category.to_lowercase();
            let matches = match filter {
                Filter::Songs => category.contains("song") || category.contains("titel"),
                Filter::Videos => category.contains("video"),
                Filter::Isrc => true,
            };
            if !matches {
                continue;
            }
        }
        if shelf.get("title").is_some()
            && shelf.get("subtitle").is_some()
            && let Some(row) = parse_item(shelf, filter)
        {
            rows.push(row);
        }
        for item in shelf["contents"].as_array().into_iter().flatten() {
            if let Some(row) = parse_item(&item["musicResponsiveListItemRenderer"], filter) {
                rows.push(row);
            }
        }
        next = next.or_else(|| {
            shelf
                .pointer("/continuations/0/nextContinuationData/continuation")
                .and_then(Value::as_str)
        });
    }
    (rows, next)
}

fn parse_item(item: &Value, filter: Filter) -> Option<Candidate> {
    let columns = &item["flexColumns"];
    let title = columns
        .pointer("/0/musicResponsiveListItemFlexColumnRenderer/text/runs/0")
        .or_else(|| item.pointer("/title/runs/0"))?;
    let watch = item.pointer("/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint")
        .or_else(|| title.pointer("/navigationEndpoint/watchEndpoint"))
        .or_else(|| item.pointer("/onTap/watchEndpoint"));
    let video = watch
        .and_then(|w| w["videoId"].as_str())
        .or_else(|| item["playlistItemData"]["videoId"].as_str())?;
    let kind = watch
        .and_then(|w| {
            w.pointer("/watchEndpointMusicSupportedConfigs/watchEndpointMusicConfig/musicVideoType")
        })
        .and_then(Value::as_str);
    let song = match filter {
        Filter::Songs => true,
        Filter::Videos => false,
        Filter::Isrc => {
            kind == Some("MUSIC_VIDEO_TYPE_ATV")
                || item
                    .pointer("/subtitle/runs/0/text")
                    .is_some_and(|v| v == "Song" || v == "Titel")
        }
    };
    let mut row = json!({"title": title["text"], "videoId":video,
        "resultType": if song { "song" } else { "video" }});
    if song && item.get("subtitle").is_none() {
        row["isExplicit"] = json!(item.pointer("/badges/0/musicInlineBadgeRenderer").is_some());
    }
    let mut artists = Vec::new();
    let metadata = columns
        .as_array()
        .into_iter()
        .flatten()
        .skip(1)
        .filter_map(|c| c.pointer("/musicResponsiveListItemFlexColumnRenderer/text/runs"))
        .chain(item.pointer("/subtitle/runs"));
    for runs in metadata {
        for run in runs.as_array()?.iter().step_by(2) {
            let Some(text) = run["text"].as_str() else {
                continue;
            };
            let browse = run
                .pointer("/navigationEndpoint/browseEndpoint/browseId")
                .and_then(Value::as_str);
            if browse.is_some_and(|id| id.starts_with("MPRE") || id.contains("release_detail")) {
                row["album"] = json!({"name":text});
            } else if browse.is_some() {
                artists.push(json!({"name":text}));
            } else if text.contains(':') && duration(&run["text"]).is_some() {
                row["duration"] = json!(text);
            } else if text.ends_with(" Aufrufe") || text.ends_with(" Aufruf") || view_count(text) {
                row["views"] = json!(text.split(' ').next());
            } else if !(matches!(text, "Song" | "Titel" | "Video" | "Single" | "Musikvideo")
                || text.len() == 4 && text.parse::<u16>().is_ok())
            {
                artists.push(json!({"name":text}));
            }
        }
    }
    row["artists"] = Value::Array(artists);
    parse(&row)
}
pub fn parse(r: &Value) -> Option<Candidate> {
    let artists: Vec<_> = r["artists"]
        .as_array()?
        .iter()
        .filter_map(|a| a["name"].as_str())
        .filter(|s| !s.trim().is_empty() && !view_count(s))
        .map(str::to_owned)
        .collect();
    let mut entry = Candidate::new(
        NAME,
        id(&r["videoId"])?,
        r["title"].as_str()?,
        artists.first()?,
        duration(&r["duration"])
            .or_else(|| r["duration_seconds"].as_f64())
            .unwrap_or_default(),
    )?;
    entry.artists = artists;
    entry.views = super::count(&r["views"]).or_else(|| super::count(&r["view_count"]));
    entry.album = string(&r["album"]["name"]);
    entry.explicit = r["isExplicit"].as_bool();
    entry.verified = r["resultType"] == "song";
    Some(entry)
}
fn view_count(name: &str) -> bool {
    let tokens = name
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    if !matches!(
        tokens.last().map(String::as_str),
        Some("wiedergabe" | "wiedergaben")
    ) {
        return false;
    }
    let numeric = &tokens[0];
    (tokens.len() == 2
        || (tokens.len() == 3 && matches!(tokens[1].as_str(), "tsd." | "mio." | "mrd.")))
        && numeric.starts_with(|c: char| c.is_ascii_digit())
        && numeric
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, ',' | '.'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::ready;

    #[test]
    fn recorded_search_pages() {
        let fixture: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/reference.json")).unwrap();
        for (label, filter) in [
            ("songs", Filter::Songs),
            ("videos", Filter::Videos),
            ("isrc", Filter::Isrc),
        ] {
            let case = fixture["searches"]
                .as_array()
                .unwrap()
                .iter()
                .find(|case| case["label"] == label)
                .unwrap();
            let expected = crate::providers::parse(NAME, &case["rows"]).unwrap();
            let (actual, _) = parse_page(&case["page"], filter);
            assert_eq!(actual.len(), expected.len(), "{label}");
            for (row, reference) in actual.iter().zip(expected) {
                assert_eq!(row, &reference, "{label}");
            }
        }
    }

    fn song() -> Value {
        json!({"musicResponsiveListItemRenderer":{
            "playlistItemData":{"videoId":"track"},
            "badges":[{"musicInlineBadgeRenderer":{}}],
            "flexColumns":[
                {"musicResponsiveListItemFlexColumnRenderer":{"text":{"runs":[{"text":"Example"}]}}},
                {"musicResponsiveListItemFlexColumnRenderer":{"text":{"runs":[
                    {"text":"A"}, {}, {"text":"B"}, {}, {"text":"1,2 Mio. Wiedergaben"}, {},
                    {"text":"Album","navigationEndpoint":{"browseEndpoint":{"browseId":"MPRE123"}}},
                    {}, {"text":"3:21"}
                ]}}}
            ]
        }})
    }

    #[test]
    fn mixed_shelves_and_isrc() {
        let mut item = song();
        item["musicResponsiveListItemRenderer"]["flexColumns"][0]["musicResponsiveListItemFlexColumnRenderer"]
            ["text"]["runs"][0]["navigationEndpoint"] = json!({"watchEndpoint":{"videoId":"track","watchEndpointMusicSupportedConfigs":{
            "watchEndpointMusicConfig":{"musicVideoType":"MUSIC_VIDEO_TYPE_ATV"}
        }}});
        let page = json!({"contents":{"sectionListRenderer":{"contents":[
            {"musicShelfRenderer":{"title":{"runs":[{"text":"Videos"}]},"contents":[song()]}},
            {"musicShelfRenderer":{"title":{"runs":[{"text":"Songs"}]},"contents":[item]}}
        ]}}});
        assert_eq!(parse_page(&page, Filter::Songs).0.len(), 1);
        let (rows, _) = parse_page(&page, Filter::Isrc);
        assert_eq!(rows.len(), 2);
        assert!(!rows[0].verified);
        assert!(rows[1].verified);
    }

    #[tokio::test]
    async fn retry_and_continue() {
        let mut calls = 0;
        let rows = search_pages(Filter::Songs, |_, token| {
            calls += 1;
            ready(Ok(match calls {
                1 => json!({}),
                2 => json!({"contents":{"sectionListRenderer":{"contents":[{"musicShelfRenderer":{
                    "contents":[song()], "continuations":[{"nextContinuationData":{"continuation":"second"}}]
                }}]}}}),
                3 => {
                    assert_eq!(token.as_deref(), Some("second"));
                    json!({"continuationContents":{"musicShelfContinuation":{"contents":vec![song(); 55]}}})
                }
                _ => panic!("unexpected extra page"),
            }))
        }).await.unwrap();
        assert_eq!(rows.len(), 50);
        assert_eq!(rows[0].artists, ["A", "B"]);
        assert_eq!(rows[0].duration, 201.0);
        assert_eq!(rows[0].album.as_deref(), Some("Album"));
        assert_eq!(rows[0].explicit, Some(true));
        assert_eq!(
            watch_url(&rows[0]),
            "https://music.youtube.com/watch?v=track"
        );
    }

    #[tokio::test]
    async fn invalid_rows_exhaust_three_attempts() {
        let mut no_id = song();
        no_id["musicResponsiveListItemRenderer"]["playlistItemData"] = Value::Null;
        let mut no_artist = song();
        no_artist["musicResponsiveListItemRenderer"]["flexColumns"][1] = Value::Null;
        let mut calls = 0;
        let rows = search_pages(Filter::Videos, |_, _| {
            calls += 1;
            ready(Ok(json!({"contents":{"sectionListRenderer":{"contents":[
                {"musicShelfRenderer":{"contents":[no_id,no_artist]}}
            ]}}})))
        })
        .await
        .unwrap();
        assert!(rows.is_empty());
        assert_eq!(calls, 3);
    }

    #[tokio::test]
    #[ignore = "requires live YouTube Music access"]
    async fn live_search() {
        let provider: &dyn SearchProvider = &YouTubeMusic;
        let rows = provider
            .search("abstrakt - nobody else", Filter::Videos)
            .await
            .unwrap();
        assert!(!rows.is_empty());
        provider.views(&rows[0].result_id).await.unwrap();
        let songs = provider
            .search("Lost Identities Moments", Filter::Songs)
            .await
            .unwrap();
        assert!(!songs.is_empty());
        assert!(songs.len() <= LIMIT);
        assert!(songs.iter().all(|row| row.verified));
        assert!(
            songs
                .iter()
                .any(|row| row.duration > 0. && row.album.is_some())
        );
        provider.search("GB2LD2210007", Filter::Isrc).await.unwrap();
    }
}
