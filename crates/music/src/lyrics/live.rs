//! Opt-in metadata requests. No redirects, browser credentials or downloaded scripts.
use crate::{Song, text::slugify};
use reqwest::{Client, Url};
use scraper::{Html, Selector};
use serde_json::Value;
use std::time::Duration;

pub fn client() -> crate::Result<Client> {
    Ok(Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("Swoopdl/0.3")
        .build()?)
}

async fn get(client: &Client, url: Url, token: Option<&str>, limit: usize) -> Option<Vec<u8>> {
    let mut request = client.get(url);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let mut response = request.send().await.ok()?;
    if !response.status().is_success()
        || response.content_length().is_some_and(|n| n > limit as u64)
    {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if bytes.len() + chunk.len() > limit {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    Some(bytes)
}

pub async fn cover(client: &Client, song: &Song) -> Option<Vec<u8>> {
    let url = Url::parse(song.fields.get("cover_url")?.as_str()?).ok()?;
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let host = url.domain()?;
    if ![
        ".scdn.co",
        ".spotifycdn.com",
        ".ytimg.com",
        ".googleusercontent.com",
        ".ggpht.com",
    ]
    .iter()
    .any(|suffix| host.ends_with(suffix))
    {
        return None;
    }
    let data = get(client, url, None, 8 * 1024 * 1024).await?;
    (data.starts_with(b"\xff\xd8\xff") || data.starts_with(b"\x89PNG\r\n\x1a\n")).then_some(data)
}

fn link(html: &str, selector: &str, base: &str, song: &Song) -> Option<Url> {
    let doc = Html::parse_document(html);
    let base = Url::parse(base).ok()?;
    let title = slugify(&song.name).replace('-', "");
    let artist = slugify(song.artists.first()?).replace('-', "");
    doc.select(&Selector::parse(selector).ok()?)
        .find_map(|item| {
            let url = base.join(item.value().attr("href")?).ok()?;
            let path = slugify(url.path()).replace('-', "");
            (url.origin() == base.origin() && path.contains(&title) && path.contains(&artist))
                .then_some(url)
        })
}

async fn page(client: &Client, url: Url, token: Option<&str>) -> Option<String> {
    String::from_utf8(get(client, url, token, 2 * 1024 * 1024).await?).ok()
}

pub async fn search(
    client: &Client,
    song: &Song,
    provider: &str,
    token: Option<&str>,
) -> Option<String> {
    let artist = song.artists.first()?;
    let query = format!("{} - {}", song.name, artist);
    let url = match provider {
        "synced" => {
            let mut url = Url::parse("https://lrclib.net/api/get").ok()?;
            url.query_pairs_mut()
                .append_pair("artist_name", artist)
                .append_pair("track_name", &song.name);
            if let Some(album) = song.fields.get("album_name").and_then(Value::as_str) {
                url.query_pairs_mut().append_pair("album_name", album);
            }
            if let Some(seconds) = song.fields.get("duration").and_then(Value::as_f64) {
                url.query_pairs_mut()
                    .append_pair("duration", &seconds.round().to_string());
            }
            url
        }
        "genius" => {
            let mut url = Url::parse("https://api.genius.com/search").ok()?;
            url.query_pairs_mut().append_pair("q", &query);
            let results: Value =
                serde_json::from_str(&page(client, url, Some(token?)).await?).ok()?;
            results["response"]["hits"]
                .as_array()?
                .iter()
                .find_map(|hit| {
                    let result = &hit["result"];
                    let url = Url::parse(result["url"].as_str()?).ok()?;
                    (url.scheme() == "https"
                        && url.domain() == Some("genius.com")
                        && slugify(result["title"].as_str()?) == slugify(&song.name)
                        && slugify(result["primary_artist"]["name"].as_str()?)
                            .contains(&slugify(artist)))
                    .then_some(url)
                })?
        }
        "azlyrics" => {
            let mut url = Url::parse("https://search.azlyrics.com/search.php").ok()?;
            url.query_pairs_mut().append_pair("q", &query);
            let html = page(client, url, None).await?;
            link(
                &html,
                "a[href*='/lyrics/']",
                "https://www.azlyrics.com",
                song,
            )?
        }
        "musixmatch" => {
            let mut url = Url::parse("https://www.musixmatch.com/search").ok()?;
            url.path_segments_mut().ok()?.push(&query).push("tracks");
            let html = page(client, url, None).await?;
            link(
                &html,
                "a[href^='/lyrics/']",
                "https://www.musixmatch.com",
                song,
            )?
        }
        _ => return None,
    };
    super::extract(provider, &page(client, url, None).await?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reject_oversized_responses_without_a_length_header() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0; 1024];
            stream.read_exact(&mut request[..3]).await.unwrap();
            stream.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n3\r\ndef\r\n0\r\n\r\n").await.unwrap();
        });
        let client = Client::builder().no_proxy().build().unwrap();
        assert!(get(&client, url, None, 5).await.is_none());
        server.await.unwrap();
    }

    #[test]
    fn links_must_match_artist_title_and_provider() {
        let song: Song = serde_json::from_value(serde_json::json!({
            "name":"Test title","artists":["Example"],"url":"test","explicit":false
        }))
        .unwrap();
        let html = r#"<a href="https://invalid.example/lyrics/Example/Test-title">x</a>
            <a href="/lyrics/Other/Test-title">x</a>
            <a href="/lyrics/Example/Test-title">x</a>"#;
        let url = link(html, "a", "https://www.musixmatch.com", &song).unwrap();
        assert_eq!(
            url.as_str(),
            "https://www.musixmatch.com/lyrics/Example/Test-title"
        );
    }
}
