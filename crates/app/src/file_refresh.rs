//! Conditional checks and staged replacements for completed HTTP downloads.

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use reqwest::{StatusCode, header};
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;
use tokio::io::AsyncWriteExt;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::app::RequestParts;
use crate::model::{Item, Status};

const INTERVAL: i64 = 24 * 60 * 60;

#[derive(Clone, Default, Deserialize, Serialize)]
pub struct State {
    last_checked: Option<i64>,
    local: Option<FileVersion>,
    etag: Option<String>,
    last_modified: Option<String>,
}

impl State {
    pub fn due(&self, now: i64) -> bool {
        self.last_checked
            .is_none_or(|last| last > now || now.saturating_sub(last) >= INTERVAL)
    }

    pub fn record_check(&mut self, now: i64) {
        self.last_checked = Some(now);
    }
}

pub fn eligible(item: &Item) -> bool {
    item.status == Status::Complete
        && item.live.is_none()
        && item.scan_pending.is_none()
        && matches!(item.url.scheme(), "http" | "https")
        && !sdl_engine::sites::gdrive::is_drive_host(&item.url)
        && item.site.is_none()
        && !item.backup_history_only
        && item.huggingface.is_none()
        && item.video.is_none()
        && item.gallery.is_none()
        && item.zip_pick.is_none()
        && item.torrent.is_none()
        && item.remote.is_none()
        && item.login.is_none()
        && item.context.post.is_none()
        && item.context.cookies.is_none()
        && item.context.curl_headers.is_none()
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
struct FileVersion {
    size: u64,
    modified: SystemTime,
}

fn version(path: &Path) -> io::Result<FileVersion> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() {
        return Err(io::Error::other("expected a regular download file"));
    }
    Ok(FileVersion {
        size: meta.len(),
        modified: meta.modified()?,
    })
}

pub struct Checked {
    state: State,
    original: FileVersion,
    replacement: Option<NamedTempFile>,
}

impl Checked {
    pub fn commit(self, item: &mut Item, now: i64) -> Result<bool, String> {
        let mut state = self.state;
        if version(&item.dest).map_err(|error| error.to_string())? != self.original {
            return Err("local file changed during the refresh check".into());
        }
        let replaced = self.replacement.is_some();
        if let Some(file) = self.replacement {
            let size = state.local.as_ref().expect("staged file version").size;
            file.persist(&item.dest)
                .map_err(|error| error.to_string())?;
            item.size = Some(size);
            item.downloaded = size;
            // Progress and resume information belong to the previous transfer.
            item.snap = None;
            item.resumable = None;
        }
        state.record_check(now);
        item.file_refresh = Some(state);
        Ok(replaced)
    }
}

pub struct Active {
    pub id: u64,
    pub url: Url,
    pub dest: PathBuf,
    pub scanner: PathBuf,
    pub result: oneshot::Receiver<Result<Checked, String>>,
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl Active {
    pub fn start(
        item: &Item,
        parts: RequestParts,
        scanner: PathBuf,
        runtime: &tokio::runtime::Handle,
        ctx: &egui::Context,
    ) -> Self {
        let (send, result) = oneshot::channel();
        let url = item.url.clone();
        let dest = item.dest.clone();
        let state = item.file_refresh.clone().unwrap_or_default();
        let checksum = item.checksum.clone();
        let ctx = ctx.clone();
        let cancel = CancellationToken::new();
        let task = runtime.spawn({
            let (url, dest, scanner) = (url.clone(), dest.clone(), scanner.clone());
            let cancel = cancel.clone();
            async move {
                let result = check_file(url, dest, state, parts, checksum, scanner, cancel).await;
                let _ = send.send(result);
                ctx.request_repaint();
            }
        });
        Self {
            id: item.id,
            url,
            dest,
            scanner,
            result,
            cancel,
            task,
        }
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.task.abort();
    }
}

async fn check_file(
    url: Url,
    dest: PathBuf,
    mut state: State,
    parts: RequestParts,
    checksum: Option<sdl_engine::verify::Hash>,
    scanner: PathBuf,
    cancel: CancellationToken,
) -> Result<Checked, String> {
    let original = version(&dest).map_err(|error| error.to_string())?;
    let client = sdl_engine::http_client(&parts.opts, &url).map_err(|error| error.to_string())?;
    let request = || {
        client
            .get(url.clone())
            .headers(parts.headers.clone())
            .header(header::ACCEPT_ENCODING, "identity")
    };
    let mut check = request();
    let mut conditional = false;
    if state.local.as_ref() == Some(&original) {
        if let Some(etag) = &state.etag {
            conditional = true;
            check = check.header(header::IF_NONE_MATCH, etag);
        } else if let Some(modified) = &state.last_modified {
            conditional = true;
            check = check.header(header::IF_MODIFIED_SINCE, modified);
        }
    }
    let mut response = check
        .send()
        .await
        .map_err(|error| error.without_url().to_string())?;
    // A redirect can point to a different resource between checks. Its validators
    // cannot establish that the representation at the original URL is unchanged.
    if response.status() == StatusCode::NOT_MODIFIED && conditional {
        if response.url() == &url {
            return Ok(Checked {
                state,
                original,
                replacement: None,
            });
        }
        response = request()
            .send()
            .await
            .map_err(|error| error.without_url().to_string())?;
    }
    if response.status() != StatusCode::OK || response.headers().contains_key(header::CONTENT_RANGE)
    {
        return Err(format!(
            "unexpected HTTP response ({})",
            response.status().as_u16()
        ));
    }
    let validator = |name| {
        (response.url() == &url)
            .then(|| {
                response
                    .headers()
                    .get(name)?
                    .to_str()
                    .ok()
                    .map(str::to_owned)
            })
            .flatten()
    };
    state.etag =
        validator(header::ETAG).filter(|tag| tag.starts_with('"') || tag.starts_with("W/\""));
    state.last_modified = validator(header::LAST_MODIFIED);

    let parent = dest
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let stage = tempfile::Builder::new()
        .prefix(".swoopdl-refresh-")
        .tempfile_in(parent)
        .map_err(|error| error.to_string())?;
    let mut file = tokio::fs::File::from_std(stage.reopen().map_err(|error| error.to_string())?);
    let expected = response.content_length();
    let mut size = 0;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| error.without_url().to_string())?
    {
        let bytes = chunk.len() as u64;
        if let Some(limit) = &parts.opts.global {
            limit.acquire(bytes).await;
        }
        file.write_all(&chunk)
            .await
            .map_err(|error| error.to_string())?;
        size += bytes;
    }
    file.flush().await.map_err(|error| error.to_string())?;
    drop(file);
    if expected.is_some_and(|expected| size != expected) {
        return Err("incomplete refresh response".into());
    }

    tokio::task::spawn_blocking(move || {
        let identical = size == original.size
            && same_contents(stage.path(), &dest, &cancel).map_err(|error| error.to_string())?;
        let replacement = if identical {
            state.local = Some(original.clone());
            None
        } else {
            if let Some(hash) = checksum
                && !sdl_engine::verify::matches(stage.path(), &hash)
                    .map_err(|error| error.to_string())?
            {
                return Err("refreshed file does not match the saved checksum".into());
            }
            if !scanner.as_os_str().is_empty() {
                let result =
                    crate::scanner::scan_files(&scanner, &[stage.path().to_owned()], || {
                        cancel.is_cancelled()
                    });
                if result != crate::scanner::ScanResult::Clean {
                    return Err(result.text().into());
                }
            }
            if let Some(hook) = parts.opts.on_file_created {
                (hook.0)(stage.path());
            }
            let permissions = dest
                .metadata()
                .and_then(|meta| stage.as_file().set_permissions(meta.permissions()));
            permissions.map_err(|error| error.to_string())?;
            stage
                .as_file()
                .sync_all()
                .map_err(|error| error.to_string())?;
            state.local = Some(version(stage.path()).map_err(|error| error.to_string())?);
            Some(stage)
        };
        Ok(Checked {
            state,
            original,
            replacement,
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

fn same_contents(a: &Path, b: &Path, cancel: &CancellationToken) -> io::Result<bool> {
    let mut a = std::fs::File::open(a)?;
    let mut b = std::fs::File::open(b)?;
    let mut left = [0; 16 * 1024];
    let mut right = [0; 16 * 1024];
    loop {
        if cancel.is_cancelled() {
            return Err(io::Error::from(io::ErrorKind::Interrupted));
        }
        let count = a.read(&mut left)?;
        if count == 0 {
            return Ok(b.read(&mut right[..1])? == 0);
        }
        b.read_exact(&mut right[..count])?;
        if left[..count] != right[..count] {
            return Ok(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[tokio::test]
    async fn checks_content_and_validators_without_touching_the_destination() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("download.txt");
        std::fs::write(&dest, b"old").unwrap();
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url =
            url::Url::parse(&format!("http://{}/file", server.local_addr().unwrap())).unwrap();
        let mut item = Item::new(
            1,
            url.clone(),
            dest.clone(),
            crate::model::Category::General,
        );
        item.status = Status::Complete;
        assert!(eligible(&item));
        let worker = std::thread::spawn(move || {
            for (conditional, response) in [
                (
                    false,
                    "200 OK\r\nContent-Length: 3\r\nETag: \"one\"\r\n\r\nold",
                ),
                (true, "304 Not Modified\r\n\r\n"),
                (
                    true,
                    "200 OK\r\nContent-Length: 4\r\nETag: \"two\"\r\n\r\nnew!",
                ),
                (false, "200 OK\r\nContent-Length: 10\r\n\r\nshort"),
            ] {
                let (mut stream, _) = server.accept().unwrap();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).unwrap();
                    request.push(byte[0]);
                }
                let request = String::from_utf8(request).unwrap().to_ascii_lowercase();
                assert_eq!(request.contains("if-none-match: \"one\""), conditional);
                write!(stream, "HTTP/1.1 {response}").unwrap();
            }
        });
        let check = |state| {
            check_file(
                url.clone(),
                dest.clone(),
                state,
                crate::app::RequestParts {
                    headers: Default::default(),
                    opts: sdl_engine::Options::default(),
                },
                None,
                Default::default(),
                CancellationToken::new(),
            )
        };
        let first = check(State::default()).await.unwrap();
        assert!(!first.commit(&mut item, 1).unwrap());
        let saved = serde_json::to_vec(&item).unwrap();
        let mut item: Item = serde_json::from_slice(&saved).unwrap();
        let state = item.file_refresh.clone().unwrap();
        assert!(!state.due(INTERVAL));
        assert!(state.due(1 + INTERVAL));
        let unchanged = check(state).await.unwrap();
        assert!(!unchanged.commit(&mut item, 1 + INTERVAL).unwrap());
        let changed = check(item.file_refresh.clone().unwrap()).await.unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"old");
        assert!(changed.commit(&mut item, 1 + 2 * INTERVAL).unwrap());
        assert_eq!(std::fs::read(&dest).unwrap(), b"new!");
        assert_eq!(item.size, Some(4));
        assert_eq!(item.downloaded, 4);
        assert!(check(State::default()).await.is_err());
        assert_eq!(std::fs::read(&dest).unwrap(), b"new!");
        worker.join().unwrap();
    }

    #[test]
    fn preserves_a_file_edited_during_refresh() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("download.txt");
        std::fs::write(&dest, b"old").unwrap();
        let original = version(&dest).unwrap();
        let mut replacement = NamedTempFile::new_in(dir.path()).unwrap();
        replacement.write_all(b"remote change").unwrap();
        let checked = Checked {
            original,
            state: State {
                local: Some(version(replacement.path()).unwrap()),
                ..State::default()
            },
            replacement: Some(replacement),
        };
        let mut item = Item::new(
            1,
            Url::parse("https://example.org/file").unwrap(),
            dest.clone(),
            crate::model::Category::General,
        );
        std::fs::write(&dest, b"local edit").unwrap();
        assert!(checked.commit(&mut item, 1).is_err());
        assert_eq!(std::fs::read(&dest).unwrap(), b"local edit");
    }
}
