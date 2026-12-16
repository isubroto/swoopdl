//! Fetch byte ranges from the original HTTP representation of a completed ZIP.

use std::io;

use reqwest::StatusCode;
use reqwest::header::{self, HeaderMap};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use url::Url;

use crate::Options;
use crate::download::{crawl_client_builder, parse_content_range, scoped_headers};
use crate::state::ResumeState;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Source {
    url: Url,
    target: Url,
    size: u64,
    etag: bool,
    validator: String,
    fallback_agent: bool,
    pub checksum: Option<crate::verify::Hash>,
}

impl Source {
    pub(crate) fn from_state(state: ResumeState) -> Option<Self> {
        if !matches!(state.url.scheme(), "http" | "https")
            || !matches!(state.final_url.scheme(), "http" | "https")
        {
            return None;
        }
        let validator = state.validators.if_range(state.final_url.host_str())?;
        Some(Self {
            url: state.url,
            target: state.final_url,
            size: state.size,
            etag: state.validators.etag.as_deref() == Some(validator),
            validator: validator.to_owned(),
            fallback_agent: state.asked_as_sdl,
            checksum: state.checksum,
        })
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    /// Write only the supplied ranges to a private copy of the archive.
    pub async fn fetch(
        &self,
        file: &mut tokio::fs::File,
        ranges: &[(u64, u64)],
        headers: &HeaderMap,
        mut options: Options,
    ) -> io::Result<()> {
        let invalid = || io::Error::other("The server did not return the original ZIP byte range.");
        if ranges.is_empty()
            || ranges
                .iter()
                .any(|&(start, end)| start >= end || end > self.size)
            || ranges.windows(2).any(|pair| pair[0].1 > pair[1].0)
            || file.metadata().await?.len() != self.size
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid ZIP repair range",
            ));
        }
        if self.fallback_agent
            && let Some(agent) = options.agent_fallback.take()
        {
            options.user_agent = agent;
        }
        let client = crawl_client_builder(&options, &self.target)
            .map_err(io::Error::other)?
            .no_gzip()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| io::Error::other(e.without_url()))?;
        let mut headers = scoped_headers(headers, &self.url, &self.target);
        for name in [header::RANGE, header::IF_RANGE, header::ACCEPT_ENCODING] {
            headers.remove(name);
        }
        let validator = if self.etag {
            header::ETAG
        } else {
            header::LAST_MODIFIED
        };
        for &(start, end) in ranges {
            let mut response = client
                .get(self.target.clone())
                .headers(headers.clone())
                .header(header::ACCEPT_ENCODING, "identity")
                .header(header::RANGE, format!("bytes={start}-{}", end - 1))
                .header(header::IF_RANGE, &self.validator)
                .send()
                .await
                .map_err(|e| io::Error::other(e.without_url()))?;
            let response_headers = response.headers();
            if response.status() != StatusCode::PARTIAL_CONTENT
                || !matches!(parse_content_range(response_headers), Ok((a, b, Some(size))) if (a, b, size) == (start, end - 1, self.size))
                || response_headers
                    .get_all(&validator)
                    .iter()
                    .any(|v| v != self.validator.as_str())
                || response_headers
                    .get_all(header::CONTENT_ENCODING)
                    .iter()
                    .any(|v| v != "identity")
            {
                return Err(invalid());
            }
            file.seek(io::SeekFrom::Start(start)).await?;
            let mut left = end - start;
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|e| io::Error::other(e.without_url()))?
            {
                let bytes = chunk.len() as u64;
                left = left.checked_sub(bytes).ok_or_else(invalid)?;
                if let Some(limiter) = &options.global {
                    limiter.clone().reserve(bytes).await.keep(bytes);
                }
                file.write_all(&chunk).await?;
            }
            if left != 0 {
                return Err(invalid());
            }
        }
        file.sync_all().await
    }
}
