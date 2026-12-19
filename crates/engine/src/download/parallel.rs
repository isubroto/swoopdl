//! Parallel HTTP sources. Sample offsets and worker rotation adapted from
//! Mister Download Manager eb4871d, crates/engine/src/mirrors.rs (GPL-3.0-or-later).
use super::*;
use futures::{StreamExt, stream};
use std::sync::atomic::AtomicBool;

const SAMPLE: u64 = 16 * 1024;
const PROBE_LIMIT: usize = 4;

pub(super) struct Source {
    url: Url,
    client: Client,
    active: AtomicBool,
}

impl Source {
    pub(super) fn drop_from(&self, ctx: &Ctx) {
        if self.active.swap(false, Ordering::Relaxed) {
            ctx.shared.event(format!(
                "Mirror {} failed. Reassigning ranges",
                self.url.host_str().unwrap_or_default()
            ));
        }
    }

    pub(super) async fn range(&self, ctx: &Ctx, from: u64, to: u64) -> Result<Body, Error> {
        if !self.active.load(Ordering::Relaxed) {
            return Err(Error::RangesUnavailable);
        }
        cancellable(
            &ctx.cancel,
            checked_range(ctx, &self.client, &self.url, &HeaderMap::new(), from, to),
        )
        .await
    }
}

// Keep worker zero on the original response. Skip retired sources on every assignment.
pub(super) fn source_for(id: WorkerId, sources: &[Source]) -> Option<&Source> {
    if id == 0 || sources.is_empty() {
        return None;
    }
    let mut active = sources.iter().filter(|s| s.active.load(Ordering::Relaxed));
    let slot = id as usize % (active.clone().count() + 1);
    active.nth(slot.checked_sub(1)?)
}

pub(super) fn mirror_fault(e: &Error) -> bool {
    !e.is_fatal() || matches!(e, Error::FileChanged | Error::NoRanges)
}

async fn checked_range(
    ctx: &Ctx,
    client: &Client,
    url: &Url,
    headers: &HeaderMap,
    from: u64,
    to: u64,
) -> Result<Body, Error> {
    let response = build(client, url.clone(), None, headers, &ctx.opts.user_agent)
        .header(header::ACCEPT_ENCODING, "identity")
        .header(header::RANGE, format!("bytes={from}-{}", to - 1))
        .send()
        .await?;
    if response.status() != StatusCode::PARTIAL_CONTENT {
        return Err(Error::Status(response.status()));
    }
    let h = response.headers();
    if parse_content_range(h)? != (from, to - 1, Some(ctx.size))
        || response.content_length().is_some_and(|n| n != to - from)
        || h.get(header::CONTENT_ENCODING)
            .is_some_and(|v| v != "identity")
        || (!ctx.web_page_ok && is_web_page(h))
    {
        return Err(Error::BadRange("unexpected source range".into()));
    }
    if let (Some(expected), Some(hash)) = (&ctx.opts.checksum, crate::verify::Hash::from_headers(h))
        && expected.algo == hash.algo
        && expected != &hash
    {
        return Err(Error::FileChanged);
    }
    Ok(Body::Http(response))
}

async fn sample(
    ctx: &Ctx,
    client: &Client,
    url: &Url,
    headers: &HeaderMap,
) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::with_capacity(3 * SAMPLE as usize);
    for start in [0, ctx.size / 2 / SAMPLE * SAMPLE, ctx.size - SAMPLE] {
        let mut body = checked_range(ctx, client, url, headers, start, start + SAMPLE).await?;
        let end = bytes.len() + SAMPLE as usize;
        while let Some(chunk) = body.chunk().await? {
            if chunk.len() > end - bytes.len() {
                return Err(Error::FileChanged);
            }
            bytes.extend_from_slice(&chunk);
        }
        if bytes.len() != end {
            return Err(Error::ShortBody);
        }
    }
    Ok(bytes)
}

pub(super) async fn verify(ctx: &Ctx, saved: &ResumeState) -> Result<Vec<Source>, Error> {
    let opts = &ctx.opts;
    if !opts.parallel_mirrors
        || opts.mirrors.is_empty()
        || opts.connections() < 2
        || ctx.size <= INITIAL_PIECE
        || ctx.size / 2 < opts.min_split
        || ctx.ftp.is_some()
        || opts.post.is_some()
        || saved.final_get
        || opts.unlocker.is_some()
        || opts.capture_guard.is_some()
        || !opts.checksum.as_ref().is_some_and(is_mirror_checksum)
        || !matches!(saved.url.scheme(), "http" | "https")
    {
        return Ok(Vec::new());
    }

    let own = ctx.target();
    let mut seen = HashSet::from([saved.url.clone(), own.url.clone()]);
    let urls = opts
        .mirrors
        .iter()
        .filter(|url| {
            is_mirror_url(url)
                && (saved.url.scheme() != "https" || url.scheme() == "https")
                && seen.insert((*url).clone())
        })
        .take(32)
        .cloned()
        .collect::<Vec<_>>();
    if urls.is_empty() {
        return Ok(Vec::new());
    }
    ctx.shared.event("Checking mirror ranges and sample bytes");
    let mut verified = Vec::new();
    let check = async {
        let Ok(reference) = sample(ctx, &ctx.client, &own.url, &own.headers).await else {
            return;
        };
        ctx.learn_ranges(true);
        let checks = stream::iter(urls)
            .map(|url| async move {
                // Separate routing and empty request headers. Never follow a mirror redirect
                // to another origin or downgrade a secure request.
                let client = client_builder(opts, &url, &AsGet::default(), &Default::default())
                    .ok()?
                    .redirect(reqwest::redirect::Policy::none())
                    .build()
                    .ok()?;
                let bytes = sample(ctx, &client, &url, &HeaderMap::new()).await.ok()?;
                Some((
                    Source {
                        url,
                        client,
                        active: AtomicBool::new(true),
                    },
                    bytes,
                ))
            })
            .buffer_unordered(PROBE_LIMIT);
        tokio::pin!(checks);
        while let Some(result) = checks.next().await {
            if let Some((source, bytes)) = result
                && bytes == reference
            {
                ctx.shared.event(format!(
                    "Verified mirror {}",
                    source.url.host_str().unwrap_or_default()
                ));
                verified.push(source);
                if verified.len() >= opts.connections() as usize - 1 {
                    break;
                }
            } else {
                ctx.shared.event("Mirror failed range or sample checks");
            }
        }
    };
    tokio::select! {
        () = ctx.cancel.cancelled() => return Err(Error::Cancelled),
        result = tokio::time::timeout(Duration::from_secs(6), check) => {
            if result.is_err() { ctx.shared.event("Mirror checks timed out"); }
        }
    }
    Ok(verified)
}
