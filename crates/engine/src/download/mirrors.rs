use super::{
    Destination, Error, Options, Outcome, Request, Shared, Snapshot, State, naming, run_fresh,
    state_path,
};
use reqwest::header::HeaderMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, atomic::Ordering};
use tokio_util::sync::CancellationToken;
use url::Url;

/// A mirror must be an explicit HTTP(S) URL without embedded credentials.
pub fn is_mirror_url(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
}

pub fn is_mirror_checksum(hash: &crate::verify::Hash) -> bool {
    use crate::verify::Algo;
    matches!(
        (hash.algo, hash.value.len()),
        (Algo::Sha256, 32) | (Algo::Sha512, 64)
    )
}

fn source_failure(error: &Error) -> bool {
    error.link_dead()
        || error.transient()
        || matches!(error, Error::Status(status) if status.is_server_error() || *status == reqwest::StatusCode::REQUEST_TIMEOUT)
        || matches!(
            error,
            Error::BadRange(_)
                | Error::FileChanged
                | Error::RangesUnavailable
                | Error::NoRanges
                | Error::ChecksumMismatch(_)
        )
}

pub(super) struct MirrorFallback {
    dest: PathBuf,
    options: Options,
}

impl MirrorFallback {
    pub(super) fn new(primary: &Url, dest: &Path, options: &Options) -> Option<Self> {
        if options.mirrors.is_empty()
            || !matches!(primary.scheme(), "http" | "https")
            || options.post.is_some()
            || options.unlocker.is_some()
            || options.capture_guard.is_some()
            || !options.checksum.as_ref().is_some_and(is_mirror_checksum)
        {
            return None;
        }
        let mut options = options.clone();
        let mut seen = std::collections::HashSet::from([primary.clone()]);
        options.mirrors.retain(|url| {
            is_mirror_url(url)
                && (primary.scheme() != "https" || url.scheme() == "https")
                && seen.insert(url.clone())
        });
        (!options.mirrors.is_empty()).then(|| Self {
            dest: dest.to_owned(),
            options,
        })
    }

    pub(super) async fn after(
        mut self,
        primary: Result<Outcome, Error>,
        shared: Arc<Shared>,
        cancel: CancellationToken,
    ) -> Result<Outcome, Error> {
        let failure = match primary {
            Err(error) if source_failure(&error) => error,
            result => return result,
        };
        let _reservation =
            naming::reserve(&self.dest).ok_or_else(|| Error::InUse(self.dest.clone()))?;
        let original = shared.view.lock().unwrap().clone();
        let planner = shared.planner.lock().unwrap().take();
        let result = self.try_mirrors(failure, &shared, &cancel).await;
        if result.is_err() {
            *shared.planner.lock().unwrap() = planner;
            let mut view = shared.view.lock().unwrap();
            let events = std::mem::take(&mut view.events);
            *view = Snapshot { events, ..original };
        }
        result
    }

    async fn try_mirrors(
        &mut self,
        mut failure: Error,
        shared: &Arc<Shared>,
        cancel: &CancellationToken,
    ) -> Result<Outcome, Error> {
        let folder = self
            .dest
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        std::fs::create_dir_all(folder)?;
        let name = self
            .dest
            .file_name()
            .unwrap_or(std::ffi::OsStr::new("download"));
        let mirrors = std::mem::take(&mut self.options.mirrors);
        for (index, url) in mirrors.into_iter().enumerate() {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            // Same volume as the destination, separate from the primary's resumable data.
            let stage = tempfile::Builder::new()
                .prefix(".sdl-mirror-")
                .tempdir_in(folder)?;
            *shared.planner.lock().unwrap() = None;
            shared.best_speed.store(0, Ordering::Relaxed);
            {
                let mut view = shared.view.lock().unwrap();
                view.state = State::Probing;
                view.downloaded = 0;
                view.connections.clear();
            }
            shared.event(format!("Trying mirror {} after source failure", index + 1));
            let mut options = self.options.clone();
            options.speed_limit = shared.limiter.get();
            if let Some(agent) = options.agent_fallback.take() {
                options.user_agent = agent;
            }
            let result = run_fresh(
                Request {
                    url,
                    headers: HeaderMap::new(),
                    dest: Destination::File(stage.path().join(name)),
                },
                options,
                shared.clone(),
                cancel.clone(),
                None,
                Some(&self.dest),
            )
            .await;
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            match result {
                Ok(outcome) => {
                    let dest = if self.dest.exists() {
                        naming::unique_path(folder, &name.to_string_lossy())
                    } else {
                        self.dest.clone()
                    };
                    tempfile::TempPath::try_from_path(outcome.path)?
                        .persist_noclobber(&dest)
                        .map_err(|e| e.error)?;
                    let _ = std::fs::remove_file(naming::part_path(&self.dest));
                    let _ = std::fs::remove_file(state_path(&self.dest));
                    return Ok(Outcome {
                        path: dest,
                        size: outcome.size,
                    });
                }
                Err(error) if source_failure(&error) => failure = error,
                Err(error) => return Err(error),
            }
        }
        Err(failure)
    }
}
