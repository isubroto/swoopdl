//! Read a ZIP over HTTP ranges and save individual entries.

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use reqwest::header::{self, HeaderMap, HeaderName, HeaderValue};
use reqwest::{Client, Response, StatusCode};
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;
use url::Url;
use zip::ZipArchive;

use sdl_engine::Options;

const BLOCK: u64 = 64 * 1024;
const LIST_LIMIT: u64 = 16 * 1024 * 1024;
pub struct Archive(ZipArchive<RangeReader>);

struct Source {
    client: Client,
    url: Url,
    headers: HeaderMap,
    retries: u32,
    delay: std::time::Duration,
    global: Option<Arc<sdl_engine::limiter::Limiter>>,
    queue: Option<Arc<sdl_engine::limiter::Limiter>>,
}

impl Source {
    async fn retry<T, F: Future<Output = io::Result<T>>>(
        &self,
        mut work: impl FnMut() -> F,
    ) -> io::Result<T> {
        for _ in 0..self.retries {
            match work().await {
                Err(error) if error.kind() == io::ErrorKind::ConnectionAborted => {
                    tokio::time::sleep(self.delay).await
                }
                result => return result,
            }
        }
        work().await
    }

    async fn request(&self, start: u64, end: u64) -> io::Result<Response> {
        let response = self
            .client
            .get(self.url.clone())
            .headers(self.headers.clone())
            .header(header::RANGE, format!("bytes={start}-{end}"))
            .send()
            .await
            .map_err(|err| io::Error::new(io::ErrorKind::ConnectionAborted, err.without_url()))?;
        if response.status().is_server_error() || response.status() == StatusCode::TOO_MANY_REQUESTS
        {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                format!("HTTP {}", response.status()),
            ));
        }
        Ok(response)
    }
}

async fn range_body(
    mut response: Response,
    start: u64,
    end: u64,
    expected_size: Option<u64>,
) -> io::Result<(u64, Vec<u8>)> {
    if response.status() == StatusCode::OK {
        return Err(io::Error::other(if expected_size.is_some() {
            "The ZIP changed while it was open. Open Preview again."
        } else {
            "This server does not support byte ranges."
        }));
    }
    if response.status() != StatusCode::PARTIAL_CONTENT {
        return Err(io::Error::other(format!("HTTP {}", response.status())));
    }
    let invalid = || io::Error::other("The server returned an invalid byte range.");
    let headers = response.headers();
    if headers
        .get_all(header::CONTENT_ENCODING)
        .iter()
        .any(|encoding| encoding != "identity")
    {
        return Err(invalid());
    }
    let content_range = headers
        .get(header::CONTENT_RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("bytes "))
        .and_then(|value| value.split_once('/'));
    let Some((span, total)) = content_range else {
        return Err(invalid());
    };
    let size = total.parse::<u64>().map_err(|_| invalid())?;
    let (first, last) = span.split_once('-').ok_or_else(invalid)?;
    if first.parse().ok() != Some(start) || last.parse().ok() != Some(end) || end >= size {
        return Err(invalid());
    }
    if expected_size.is_some_and(|expected| expected != size) {
        return Err(io::Error::other(
            "The ZIP changed while it was open. Open Preview again.",
        ));
    }
    let len = (end - start + 1) as usize;
    let mut bytes = Vec::with_capacity(len);
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|err| io::Error::new(io::ErrorKind::ConnectionAborted, err.without_url()))?
    {
        if chunk.len() > len - bytes.len() {
            return Err(invalid());
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.len() != len {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionAborted,
            "Incomplete ZIP range.",
        ));
    }
    Ok((size, bytes))
}

fn validator(headers: &HeaderMap) -> Option<(HeaderName, HeaderValue)> {
    if let Some(tag) = headers
        .get(header::ETAG)
        .filter(|tag| tag.as_bytes().starts_with(b"\""))
    {
        return Some((header::ETAG, tag.clone()));
    }
    headers
        .get(header::LAST_MODIFIED)
        .map(|value| (header::LAST_MODIFIED, value.clone()))
}

async fn open_source(
    mut url: Url,
    mut headers: HeaderMap,
    options: Options,
) -> io::Result<(Source, u64, Option<(HeaderName, HeaderValue)>)> {
    for name in [header::RANGE, header::IF_RANGE] {
        headers.remove(name);
    }
    for _ in 0..=10 {
        headers.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("identity"),
        );
        let client =
            sdl_engine::download::metadata_client(&options, &url).map_err(io::Error::other)?;
        let mut source = Source {
            client,
            url: url.clone(),
            headers: headers.clone(),
            retries: options.max_retries,
            delay: options.retry_delay,
            global: options.global.clone(),
            queue: options.queue_limit.clone(),
        };
        let response = source.retry(|| source.request(0, 0)).await?;
        if matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            let next = response
                .headers()
                .get(header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .and_then(|location| url.join(location).ok())
                .filter(|next| matches!(next.scheme(), "http" | "https"))
                .ok_or_else(|| io::Error::other("The ZIP address returned an invalid redirect."))?;
            if next.origin() != url.origin() {
                headers.clear();
            }
            url = next;
            continue;
        }
        let validator = validator(response.headers());
        let (size, _) = range_body(response, 0, 0, None).await?;
        if let Some((_, value)) = &validator {
            source.headers.insert(header::IF_RANGE, value.clone());
        }
        return Ok((source, size, validator));
    }
    Err(io::Error::other(
        "The ZIP address returned too many redirects.",
    ))
}

struct RangeReader {
    source: Source,
    size: u64,
    validator: Option<(HeaderName, HeaderValue)>,
    position: u64,
    cache_start: u64,
    cache: Vec<u8>,
    listing: Arc<AtomicBool>,
    listed_bytes: u64,
    limit: Arc<sdl_engine::limiter::Limiter>,
    rt: Handle,
    cancel: CancellationToken,
}

fn cancelled() -> io::Error {
    io::Error::other("Cancelled")
}

impl Read for RangeReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.cancel.is_cancelled() {
            return Err(cancelled());
        }
        if out.is_empty() || self.position >= self.size {
            return Ok(0);
        }
        let listing = self.listing.load(Ordering::Relaxed);
        if listing && self.position < self.size.saturating_sub(LIST_LIMIT) {
            return Err(io::Error::other(
                "The ZIP directory is too large to preview.",
            ));
        }
        if self.position < self.cache_start
            || self.position - self.cache_start >= self.cache.len() as u64
        {
            let start = self.position / BLOCK * BLOCK;
            let end = start.saturating_add(BLOCK - 1).min(self.size - 1);
            if listing {
                self.listed_bytes += end - start + 1;
                if self.listed_bytes > LIST_LIMIT {
                    return Err(io::Error::other(
                        "The ZIP directory is too large to preview.",
                    ));
                }
            }
            let bytes = self.rt.block_on(async {
                tokio::select! {
                    _ = self.cancel.cancelled() => Err(cancelled()),
                    result = async {
                        self.source.retry(|| async {
                            for limit in [Some(&self.limit),self.source.global.as_ref(),self.source.queue.as_ref()].into_iter().flatten() {
                                limit.acquire(end-start+1).await;
                            }
                            let response=self.source.request(start,end).await?;
                            if let Some((name,value))=&self.validator && response.headers().get(name).is_some_and(|actual|actual!=value) {
                                return Err(io::Error::other("The ZIP changed while it was open. Open Preview again."));
                            }
                            range_body(response,start,end,Some(self.size)).await.map(|(_,bytes)| bytes)
                        }).await
                    } => result,
                }
            })?;
            self.cache = bytes;
            self.cache_start = start;
        }
        let bytes = &self.cache[(self.position - self.cache_start) as usize..];
        let count = bytes.len().min(out.len());
        out[..count].copy_from_slice(&bytes[..count]);
        self.position += count as u64;
        Ok(count)
    }
}

impl Seek for RangeReader {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        self.position = match from {
            SeekFrom::Start(position) => Some(position),
            SeekFrom::Current(delta) => self.position.checked_add_signed(delta),
            SeekFrom::End(delta) => self.size.checked_add_signed(delta),
        }
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid ZIP offset"))?;
        Ok(self.position)
    }
}

pub struct Entry {
    pub index: usize,
    pub name: String,
    pub size: u64,
    pub downloadable: bool,
    pub crc32: u32,
}

/// Open an HTTP ZIP and read its directory. Call from a blocking worker on `rt`.
pub fn list(
    rt: Handle,
    url: Url,
    headers: HeaderMap,
    options: Options,
    cancel: CancellationToken,
) -> Result<(Archive, Vec<Entry>), String> {
    let limit = Arc::new(sdl_engine::limiter::Limiter::new(options.speed_limit));
    list_limited(rt, url, headers, options, cancel, limit)
}

pub fn list_limited(
    rt: Handle,
    url: Url,
    headers: HeaderMap,
    options: Options,
    cancel: CancellationToken,
    limit: Arc<sdl_engine::limiter::Limiter>,
) -> Result<(Archive, Vec<Entry>), String> {
    let opened = rt
        .block_on(async {
            tokio::select! {
                _ = cancel.cancelled() => Err(cancelled()),
                result = open_source(url, headers, options) => result,
            }
        })
        .map_err(|err| err.to_string())?;
    let (source, size, validator) = opened;
    let listing = Arc::new(AtomicBool::new(true));
    let archive = ZipArchive::new(RangeReader {
        source,
        size,
        validator,
        position: 0,
        cache_start: 0,
        cache: Vec::new(),
        listing: listing.clone(),
        listed_bytes: 0,
        limit,
        rt,
        cancel,
    })
    .map_err(|err| err.to_string())?;
    listing.store(false, Ordering::Relaxed);
    let entries = (0..archive.len())
        .map(|index| {
            let file = archive.by_index_data(index)?;
            let name = file
                .name()
                .map(|name| name.into_owned())
                .unwrap_or_else(|_| String::from_utf8_lossy(file.name_raw()).into_owned());
            Ok(Entry {
                index,
                name,
                size: file.size(),
                crc32: file.crc32(),
                downloadable: file.is_file() && !file.encrypted(),
            })
        })
        .collect::<zip::result::ZipResult<_>>()
        .map_err(|err| err.to_string())?;
    Ok((Archive(archive), entries))
}

/// Verify and save one file. Replace the destination only after the entry is complete.
pub fn save(
    archive: &mut Archive,
    index: usize,
    path: &Path,
    cancel: &CancellationToken,
) -> Result<(), String> {
    write_entry(archive, index, path, cancel, true, |_| {})
}

/// Publish a selected entry only if its name is still free.
pub fn save_new(
    archive: &mut Archive,
    index: usize,
    path: &Path,
    cancel: &CancellationToken,
    progress: impl FnMut(u64),
) -> Result<(), String> {
    write_entry(archive, index, path, cancel, false, progress)
}

fn write_entry(
    archive: &mut Archive,
    index: usize,
    path: &Path,
    cancel: &CancellationToken,
    replace: bool,
    mut progress: impl FnMut(u64),
) -> Result<(), String> {
    let mut entry = archive.0.by_index(index).map_err(|err| err.to_string())?;
    if !entry.is_file() || entry.encrypted() {
        return Err("This ZIP entry cannot be saved.".to_owned());
    }
    let size = entry.size();
    let result = (|| -> io::Result<()> {
        let dir = path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        let mut written = 0;
        let mut buffer = [0; 32 * 1024];
        loop {
            if cancel.is_cancelled() {
                return Err(cancelled());
            }
            let count = entry.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            if count as u64 > size - written {
                return Err(io::Error::other(
                    "The ZIP entry size does not match its directory.",
                ));
            }
            temp.write_all(&buffer[..count])?;
            written += count as u64;
            progress(written);
        }
        if written != size {
            return Err(io::Error::other(
                "The ZIP entry size does not match its directory.",
            ));
        }
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        temp.as_file().sync_all()?;
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        if replace {
            temp.persist(path)?;
        } else {
            temp.persist_noclobber(path)?;
        }
        Ok(())
    })();
    result.map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sdl_labserver::{Config, LabServer};

    #[tokio::test]
    async fn lists_and_saves_using_ranges_and_preserves_destination_on_crc_error() {
        let dir = tempfile::tempdir().unwrap();
        let file = std::fs::File::create(dir.path().join("archive.zip")).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        writer.start_file("unselected.bin", stored).unwrap();
        writer.write_all(&vec![0; 8 * BLOCK as usize]).unwrap();
        writer.start_file("broken.txt", stored).unwrap();
        writer.write_all(b"original CRC contents").unwrap();
        let deflated = stored.compression_method(zip::CompressionMethod::Deflated);
        writer.start_file("folder/selected.txt", deflated).unwrap();
        writer.write_all(b"selected contents").unwrap();
        drop(writer.finish().unwrap());
        let path = dir.path().join("archive.zip");
        let mut bytes = std::fs::read(&path).unwrap();
        let corrupt_at = bytes
            .windows(b"original CRC contents".len())
            .position(|bytes| bytes == b"original CRC contents")
            .unwrap();
        bytes[corrupt_at] ^= 1;
        std::fs::write(path, &bytes).unwrap();

        let server = LabServer::start(Config {
            files: Some(dir.path().to_owned()),
            ..Default::default()
        })
        .await
        .unwrap();
        let url = Url::parse(&server.url("/files/archive.zip")).unwrap();
        let rt = Handle::current();
        let (mut archive, entries) = tokio::task::spawn_blocking(move || {
            list(
                rt,
                url,
                HeaderMap::new(),
                Options::default(),
                CancellationToken::new(),
            )
            .unwrap()
        })
        .await
        .unwrap();
        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            ["unselected.bin", "broken.txt", "folder/selected.txt"]
        );
        let output = dir.path().join("file.txt");
        let path = output.clone();
        tokio::task::spawn_blocking(move || {
            let cancel = CancellationToken::new();
            save(&mut archive, 2, &path, &cancel).unwrap();
            assert!(save(&mut archive, 1, &path, &cancel).is_err());
        })
        .await
        .unwrap();
        assert_eq!(std::fs::read(output).unwrap(), b"selected contents");
        let log = server.log();
        assert!(!log.is_empty());
        assert!(
            log.iter().all(|request| {
                let span = request
                    .range
                    .as_deref()
                    .unwrap()
                    .strip_prefix("bytes=")
                    .unwrap();
                let (first, last) = span.split_once('-').unwrap();
                let first = first.parse::<u64>().unwrap();
                let last = last.parse::<u64>().unwrap();
                request.method == "GET" && (last == 0 || first >= 6 * BLOCK)
            }),
            "{log:?}"
        );
    }

    #[tokio::test]
    async fn rejects_servers_that_ignore_the_range() {
        let server = LabServer::start(Config::default()).await.unwrap();
        let url = Url::parse(&server.url("/gen/1M/archive.zip?no_range=1")).unwrap();
        let result = open_source(url, HeaderMap::new(), Options::default()).await;
        assert!(
            matches!(result, Err(error) if error.to_string() == "This server does not support byte ranges.")
        );
        server.settled().await;
        let log = server.log();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].range.as_deref(), Some("bytes=0-0"));
    }
}
