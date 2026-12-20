//! Adapted from the page recovery path in Mister Download Manager 1783656
//! (GPL-3.0-or-later). Only the original file origin receives download headers.
use super::*;

impl Ctx {
    pub(super) async fn fresh_from_page(&self, old: &Target) -> Option<(Url, HeaderMap)> {
        let page = self.opts.renewal_page.as_ref()?;
        if self.opts.post.is_some()
            || self.opts.unlocker.is_some()
            || self.opts.capture_guard.is_some()
            || page == &old.url
            || !is_mirror_url(page)
            || (old.url.scheme() == "https" && page.scheme() != "https")
            || self.origin.as_ref().is_some_and(|(url, _)| url == page)
        {
            return None;
        }
        let validators = self.validators.lock().unwrap().clone();
        let etag = validators.etag.as_deref().filter(|tag| {
            tag.starts_with('"') && validators.etag_host.as_deref() == old.url.host_str()
        });
        if etag.is_none() && !self.opts.checksum.as_ref().is_some_and(is_mirror_checksum) {
            self.shared.event(
                "Page renewal requires a strong ETag or a trusted SHA-256 or SHA-512 checksum",
            );
            return None;
        }
        self.shared
            .event("Looking for a fresh link on the original page");
        let lookup = async {
            let response = self
                .client
                .get(page.clone())
                .header(header::USER_AGENT, &self.opts.user_agent)
                .send()
                .await
                .ok()?;
            if response.status() != StatusCode::OK
                || !is_web_page(response.headers())
                || response.url().origin() != page.origin()
            {
                return None;
            }
            let at = response.url().clone();
            let body = read_up_to(response, PAGE_PEEK, &self.cancel).await.ok()?;
            let link = sites::samefile::same_file_link_where(
                &String::from_utf8_lossy(&body),
                &at,
                &old.url,
                |u| {
                    is_mirror_url(u)
                        && u.origin() == old.url.origin()
                        && (u.path() != old.url.path() || u.query() != old.url.query())
                },
            )?;
            let mut headers = old.headers.clone();
            headers.insert(header::RANGE, HeaderValue::from_static("bytes=0-0"));
            let (resp, mut headers, _) = get_with_guard(
                &self.client,
                link,
                headers,
                None,
                &self.opts.user_agent,
                &self.cancel,
                &self.opts,
            )
            .await
            .ok()?;
            headers.remove(header::RANGE);
            if resp.status() != StatusCode::PARTIAL_CONTENT
                || resp.url().origin() != old.url.origin()
                || resp.url() == &old.url
                || is_web_page(resp.headers())
                || parse_content_range(resp.headers()).ok()? != (0, 0, Some(self.size))
                || etag.is_some_and(|tag| header_str(resp.headers(), header::ETAG) != Some(tag))
            {
                return None;
            }
            Some((resp.url().clone(), headers))
        };
        tokio::select! {
            biased;
            _ = self.cancel.cancelled() => None,
            result = tokio::time::timeout(Duration::from_secs(20), lookup) => result.ok().flatten(),
        }
    }
}
