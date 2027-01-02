use super::{
    Candidate, Filter, ProviderFuture, SearchProvider, bandcamp, piped, sliderkz, soundcloud,
    youtube,
};
use anyhow::{Context, bail, ensure};
use serde_json::Value;
use url::Url;

/// Transport boundary for offline replays and the app's managed helper process.
pub trait SearchBackend: Send + Sync {
    fn flat(&self, _request: String) -> ProviderFuture<'_, Value> {
        Box::pin(async { bail!("Search requires the installed yt-dlp helper") })
    }
    fn get(&self, url: Url) -> ProviderFuture<'_, Value> {
        Box::pin(async move {
            let client = reqwest::Client::builder()
                .user_agent(concat!("Swoopdl/", env!("CARGO_PKG_VERSION")))
                .redirect(reqwest::redirect::Policy::none())
                .timeout(std::time::Duration::from_secs(20))
                .build()?;
            let mut response = client
                .get(url)
                .header("Accept", "application/json")
                .header("Accept-Encoding", "identity")
                .send()
                .await
                .map_err(|e| e.without_url())?;
            ensure!(
                response.status().is_success(),
                "Search returned {}",
                response.status()
            );
            let content_type = response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default();
            ensure!(
                !content_type.starts_with("text/html"),
                "Provider returned HTML instead of metadata"
            );
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|e| e.without_url())? {
                ensure!(
                    bytes.len() + chunk.len() <= 4 * 1024 * 1024,
                    "Search response too large"
                );
                bytes.extend_from_slice(&chunk);
            }
            Ok(serde_json::from_slice(&bytes)?)
        })
    }
}

pub(crate) struct Live<'a> {
    pub name: &'static str,
    pub backend: &'a dyn SearchBackend,
}

impl SearchProvider for Live<'_> {
    fn independent_passes(&self) -> bool {
        self.name == piped::NAME
    }

    fn search<'a>(&'a self, q: &'a str, filter: Filter) -> ProviderFuture<'a, Vec<Candidate>> {
        Box::pin(async move {
            ensure!(!q.trim().is_empty(), "Missing search text");
            // Only Piped has separate song/video passes and supports ISRC lookup.
            if self.name != piped::NAME && filter != Filter::Songs {
                return Ok(vec![]);
            }
            match self.name {
                youtube::NAME => youtube::search(self.backend, q).await,
                soundcloud::NAME => soundcloud::search(self.backend, q).await,
                bandcamp::NAME => bandcamp::search(self.backend, q).await,
                piped::NAME => piped::search(self.backend, q, filter).await,
                sliderkz::NAME => sliderkz::search(self.backend, q).await,
                _ => bail!("Unknown audio provider"),
            }
            .with_context(|| format!("{} search failed", self.name))
        })
    }
    fn watch_url(&self, row: &Candidate) -> String {
        match self.name {
            youtube::NAME | piped::NAME => {
                format!("https://www.youtube.com/watch?v={}", row.result_id)
            }
            bandcamp::NAME => row.result_id.clone(),
            _ => row
                .link
                .clone()
                .expect("live candidate has a checked permalink"),
        }
    }
    fn views<'a>(&'a self, _: &'a str) -> ProviderFuture<'a, u64> {
        // These providers supply counts with the search response, when available.
        Box::pin(async { Ok(0) })
    }
}

pub(super) fn checked_link(raw: &str, domain: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    let host = url.domain()?;
    (url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && (host == domain || host.ends_with(&format!(".{domain}")))
        && url.path().len() > 1)
        .then_some(url)
}
pub(super) fn video_id(row: &Candidate) -> bool {
    row.result_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
