use super::{
    Destination, Error, KeptAnswer, Options, Outcome, Request, Shared, Snapshot, State, naming,
    probe_kept, run_fresh, state_path,
};
use reqwest::header::{AUTHORIZATION, COOKIE, HeaderMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, atomic::Ordering};
use std::time::Duration;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use url::Url;

const GITHUB_PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_GITHUB_PROBES: usize = 4;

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

/// Read opt-in proxy bases from a whitespace-separated environment variable.
pub fn github_mirror_bases_from_env() -> Vec<Url> {
    std::env::var("SWOOPDL_GITHUB_MIRRORS")
        .unwrap_or_default()
        .split_whitespace()
        .filter_map(|base| Url::parse(base).ok())
        .filter(is_clean_https_url)
        .collect()
}

fn is_clean_https_url(url: &Url) -> bool {
    url.scheme() == "https" && is_mirror_url(url) && url.query().is_none()
}

fn is_github_asset(url: &Url) -> bool {
    if !is_clean_https_url(url) || url.port().is_some() {
        return false;
    }
    let Some(path) = url.path().strip_prefix('/') else {
        return false;
    };
    let parts: Vec<_> = path.split('/').collect();
    if parts.contains(&"") {
        return false;
    }
    match (url.host_str(), parts.as_slice()) {
        (Some("raw.githubusercontent.com"), [_, _, _, _, ..]) => true,
        (
            Some("github.com" | "www.github.com"),
            [_, _, "raw", _, _, ..]
            | [_, _, "releases", "download", _, _]
            | [_, _, "releases", "latest", "download", _],
        ) => true,
        (Some("github.com" | "www.github.com"), [_, _, "archive", .., file]) => {
            file.ends_with(".zip") || file.ends_with(".tar.gz")
        }
        (
            Some("codeload.github.com"),
            [
                _,
                _,
                "zip" | "tar.gz" | "legacy.zip" | "legacy.tar.gz",
                _,
                ..,
            ],
        ) => true,
        _ => false,
    }
}

fn github_mirrors<'a>(
    primary: &'a Url,
    headers: &HeaderMap,
    bases: &'a [Url],
) -> impl Iterator<Item = Url> + 'a {
    let eligible = !bases.is_empty()
        && !headers.contains_key(AUTHORIZATION)
        && !headers.contains_key(COOKIE)
        && is_github_asset(primary);
    bases
        .iter()
        .filter(move |base| eligible && is_clean_https_url(base))
        .filter_map(move |base| {
            Url::parse(&format!(
                "{}/{primary}",
                base.as_str().trim_end_matches('/')
            ))
            .ok()
        })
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

async fn first_ready_mirror(urls: &[Url], options: Options) -> Option<(Url, KeptAnswer)> {
    let options = Arc::new(options);
    let mut urls = urls.iter().cloned();
    let mut probes = JoinSet::new();
    loop {
        while probes.len() < MAX_GITHUB_PROBES {
            let Some(url) = urls.next() else { break };
            let options = options.clone();
            probes.spawn(async move {
                let (_, kept) = probe_kept(url.clone(), HeaderMap::new(), &options)
                    .await
                    .ok()?;
                Some((url, kept?))
            });
        }
        if let Ok(Some(ready)) = probes.join_next().await? {
            return Some(ready);
        }
    }
}

pub(super) struct MirrorFallback {
    primary: (Url, HeaderMap),
    dest: Destination,
    options: Options,
    github_mirrors: Vec<Url>,
}

impl MirrorFallback {
    pub(super) fn new(
        primary: &Url,
        dest: &Destination,
        headers: &HeaderMap,
        options: &Options,
    ) -> Option<Self> {
        if (options.mirrors.is_empty() && options.github_mirror_bases.is_empty())
            || !matches!(primary.scheme(), "http" | "https")
            || options.post.is_some()
            || options.unlocker.is_some()
            || options.capture_guard.is_some()
            || !options.checksum.as_ref().is_some_and(is_mirror_checksum)
        {
            return None;
        }
        let explicit = match dest {
            Destination::File(_) => options.mirrors.as_slice(),
            Destination::Dir(_) => &[],
        };
        let mut seen = std::collections::HashSet::from([primary.clone()]);
        let github_mirrors: Vec<_> = github_mirrors(primary, headers, &options.github_mirror_bases)
            .filter(|url| seen.insert(url.clone()))
            .collect();
        seen.clear();
        seen.insert(primary.clone());
        let mirrors: Vec<_> = explicit
            .iter()
            .filter(|url| {
                is_mirror_url(url) && (primary.scheme() != "https" || url.scheme() == "https")
            })
            .cloned()
            .chain(github_mirrors.iter().cloned())
            .filter(|url| seen.insert(url.clone()))
            .collect();
        (!mirrors.is_empty()).then(|| {
            let mut options = options.clone();
            options.mirrors = mirrors;
            Self {
                primary: (primary.clone(), headers.clone()),
                dest: dest.clone(),
                options,
                github_mirrors,
            }
        })
    }

    pub(super) async fn preselect(
        &mut self,
        shared: &Arc<Shared>,
        cancel: &CancellationToken,
    ) -> Result<Option<Outcome>, Error> {
        if self.github_mirrors.is_empty() {
            return Ok(None);
        }
        shared.event("Checking configured GitHub mirrors");
        let ready = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(Error::Cancelled),
            ready = tokio::time::timeout(
                GITHUB_PROBE_TIMEOUT,
                first_ready_mirror(&self.github_mirrors, self.mirror_options()),
            ) => ready.ok().flatten(),
        };
        let Some((url, kept)) = ready else {
            return Ok(None);
        };
        let (dest, _) = self.destination(&shared.view.lock().unwrap())?;
        let _reservation = naming::reserve(&dest).ok_or_else(|| Error::InUse(dest.clone()))?;
        self.options.mirrors.retain(|mirror| *mirror != url);
        shared.limiter.set(self.options.speed_limit);
        shared.event("Starting with a GitHub mirror");
        match self
            .try_mirror(&dest, url, HeaderMap::new(), Some(kept), shared, cancel)
            .await
        {
            Ok(outcome) => Ok(Some(outcome)),
            Err(error) if source_failure(&error) => {
                shared.event("The selected GitHub mirror failed; trying GitHub directly");
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    fn destination(&self, original: &Snapshot) -> Result<(PathBuf, bool), Error> {
        Ok(match (&self.dest, &original.file) {
            (Destination::File(path), _) | (Destination::Dir(_), Some(path)) => {
                (path.clone(), true)
            }
            (Destination::Dir(dir), None) => {
                let name = naming::file_name(None, &original.url);
                let name = naming::fit_name(dir, &name)
                    .ok_or_else(|| Error::PathTooLong(dir.join(&name)))?;
                (naming::unique_path(dir, &name), false)
            }
        })
    }

    fn mirror_options(&self) -> Options {
        let mut options = self.options.clone();
        if let Some(agent) = options.agent_fallback.take() {
            options.user_agent = agent;
        }
        options
    }

    pub(super) async fn after(
        self,
        primary: Result<Outcome, Error>,
        shared: Arc<Shared>,
        cancel: CancellationToken,
    ) -> Result<Outcome, Error> {
        let mut failure = match primary {
            Err(error) if source_failure(&error) => error,
            result => return result,
        };
        if self.options.mirrors.is_empty() {
            return Err(failure);
        }
        let (dest, had_primary_dest) = self.destination(&shared.view.lock().unwrap())?;
        let _reservation = naming::reserve(&dest).ok_or_else(|| Error::InUse(dest.clone()))?;
        let retry_primary = matches!(failure, Error::ChecksumMismatch(_))
            && shared.used_mirror.load(Ordering::Relaxed);
        let attempts = retry_primary
            .then(|| self.primary.clone())
            .into_iter()
            .chain(
                self.options
                    .mirrors
                    .iter()
                    .cloned()
                    .map(|url| (url, HeaderMap::new())),
            );
        for (index, (url, headers)) in attempts.enumerate() {
            if retry_primary && index == 0 {
                shared.event("Mixed checksum failed. Retrying the original source alone");
            } else {
                shared.event(format!("Trying mirror {} after source failure", index + 1));
            }
            match self
                .try_mirror(&dest, url, headers, None, &shared, &cancel)
                .await
            {
                Ok(outcome) => {
                    if had_primary_dest {
                        let _ = std::fs::remove_file(naming::part_path(&dest));
                        let _ = std::fs::remove_file(state_path(&dest));
                    }
                    return Ok(outcome);
                }
                Err(error) if source_failure(&error) => failure = error,
                Err(error) => return Err(error),
            }
        }
        Err(failure)
    }

    async fn try_mirror(
        &self,
        dest: &Path,
        url: Url,
        headers: HeaderMap,
        kept: Option<KeptAnswer>,
        shared: &Arc<Shared>,
        cancel: &CancellationToken,
    ) -> Result<Outcome, Error> {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let folder = dest
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        std::fs::create_dir_all(folder)?;
        let name = dest.file_name().unwrap_or(std::ffi::OsStr::new("download"));
        // Same volume as the destination, separate from the primary's resumable data.
        let stage = tempfile::Builder::new()
            .prefix(".sdl-mirror-")
            .tempdir_in(folder)?;
        let original = shared.view.lock().unwrap().clone();
        let planner = shared.planner.lock().unwrap().take();
        let seen = shared.seen.lock().unwrap().clone();
        let best_speed = shared.best_speed.swap(0, Ordering::Relaxed);
        {
            let mut view = shared.view.lock().unwrap();
            view.state = State::Probing;
            view.downloaded = 0;
            view.connections.clear();
        }
        let mut options = self.mirror_options();
        options.speed_limit = shared.limiter.get();
        options.mirrors.clear();
        let result = async {
            let outcome = run_fresh(
                Request {
                    url,
                    headers,
                    dest: Destination::File(stage.path().join(name)),
                },
                options,
                shared.clone(),
                cancel.clone(),
                kept,
                Some(dest),
            )
            .await?;
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let dest = if dest.exists() {
                naming::unique_path(folder, &name.to_string_lossy())
            } else {
                dest.to_owned()
            };
            tempfile::TempPath::try_from_path(outcome.path)?
                .persist_noclobber(&dest)
                .map_err(|e| e.error)?;
            Ok(Outcome {
                path: dest,
                size: outcome.size,
            })
        }
        .await;
        if result.is_err() {
            *shared.planner.lock().unwrap() = planner;
            *shared.seen.lock().unwrap() = seen;
            shared.best_speed.store(best_speed, Ordering::Relaxed);
            let mut view = shared.view.lock().unwrap();
            let events = std::mem::take(&mut view.events);
            *view = Snapshot { events, ..original };
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verify::{Algo, Hash};

    #[test]
    fn recognizes_public_github_asset_urls() {
        for url in [
            "https://raw.githubusercontent.com/owner/repo/main/sub/file.txt",
            "https://github.com/owner/repo/raw/refs/heads/main/file.txt",
            "https://github.com/owner/repo/archive/refs/tags/releases/v1.zip",
            "https://codeload.github.com/owner/repo/tar.gz/refs/heads/main",
            "https://github.com/owner/repo/releases/download/v1/file.zip",
            "https://github.com/owner/repo/releases/latest/download/file.zip",
        ] {
            assert!(is_github_asset(&Url::parse(url).unwrap()), "{url}");
        }
        for url in [
            "https://github.com/owner/repo/blob/main/file.txt",
            "https://github.com/owner/repo/releases/tag/v1",
            "https://github.com/owner/repo/releases/download/v1/",
            "https://github.com/owner/repo/archive/refs/heads/main",
            "https://github.com/owner/repo/raw/main/file.txt?token=secret",
            "https://github.com/owner/repo/raw/main/file.txt#section",
            "https://user:secret@github.com/owner/repo/raw/main/file.txt",
            "https://github.com:8443/owner/repo/raw/main/file.txt",
            "https://github.com.example/owner/repo/raw/main/file.txt",
            "http://github.com/owner/repo/raw/main/file.txt",
        ] {
            assert!(!is_github_asset(&Url::parse(url).unwrap()), "{url}");
        }
    }

    #[test]
    fn automatic_mirrors_require_a_checksum_and_skip_credentialed_requests() {
        let primary =
            Url::parse("https://github.com/owner/repo/releases/download/v1/a%20b.zip").unwrap();
        let first = Url::parse("https://one.test/proxy/").unwrap();
        let second = Url::parse("https://two.test").unwrap();
        let mut options = Options {
            github_mirror_bases: vec![
                first.clone(),
                Url::parse("http://insecure.test").unwrap(),
                Url::parse("https://user:secret@private.test").unwrap(),
                Url::parse("https://query.test/?token=secret").unwrap(),
                first,
                second,
            ],
            ..Options::default()
        };
        let dest = Destination::Dir("downloads".into());
        let mut headers = HeaderMap::new();
        assert!(MirrorFallback::new(&primary, &dest, &headers, &options).is_none());
        options.checksum = Some(Hash {
            algo: Algo::Sha256,
            value: vec![0; 32],
        });
        let fallback = MirrorFallback::new(&primary, &dest, &headers, &options).unwrap();
        assert_eq!(
            fallback
                .options
                .mirrors
                .iter()
                .map(Url::as_str)
                .collect::<Vec<_>>(),
            [
                "https://one.test/proxy/https://github.com/owner/repo/releases/download/v1/a%20b.zip",
                "https://two.test/https://github.com/owner/repo/releases/download/v1/a%20b.zip",
            ]
        );
        headers.insert(AUTHORIZATION, "Bearer example".parse().unwrap());
        assert!(MirrorFallback::new(&primary, &dest, &headers, &options).is_none());
        headers.clear();
        headers.insert(COOKIE, "session=example".parse().unwrap());
        assert!(MirrorFallback::new(&primary, &dest, &headers, &options).is_none());
    }

    #[tokio::test]
    async fn directory_failover_uses_a_free_name_when_the_primary_never_opened_a_file() {
        use sha2::{Digest, Sha256};

        let lab = sdl_labserver::LabServer::start(Default::default())
            .await
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let existing = dir.path().join("file.zip");
        std::fs::write(&existing, b"existing file").unwrap();
        let mut expected = vec![0; 1024];
        sdl_labserver::content::fill(7, 0, &mut expected);
        // Exercise publication independently from HTTPS proxy URL selection.
        let fallback = MirrorFallback {
            primary: (lab.url("/primary").parse().unwrap(), HeaderMap::new()),
            dest: Destination::Dir(dir.path().to_owned()),
            github_mirrors: Vec::new(),
            options: Options {
                mirrors: vec![lab.url("/gen/1K/file.zip?seed=7").parse().unwrap()],
                checksum: Some(Hash {
                    algo: Algo::Sha256,
                    value: Sha256::digest(&expected).to_vec(),
                }),
                ..Options::default()
            },
        };
        let primary =
            Url::parse("https://github.com/owner/repo/releases/download/v1/file.zip").unwrap();
        let download = super::super::Download::spawn(primary, None, move |shared, cancel| {
            fallback.after(
                Err(Error::Status(reqwest::StatusCode::NOT_FOUND)),
                shared,
                cancel,
            )
        });
        let outcome = download.wait().await.unwrap();
        assert_eq!(outcome.path, dir.path().join("file (1).zip"));
        assert_eq!(std::fs::read(outcome.path).unwrap(), expected);
        assert_eq!(std::fs::read(existing).unwrap(), b"existing file");
    }

    #[tokio::test]
    async fn preselection_downloads_from_the_successful_probe_without_a_second_get() {
        use sha2::{Digest, Sha256};

        let lab = sdl_labserver::LabServer::start(Default::default())
            .await
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let missing = lab.url("/missing").parse().unwrap();
        let ready = lab.url("/gen/1K/mirror.zip?seed=7").parse().unwrap();
        let mut expected = vec![0; 1024];
        sdl_labserver::content::fill(7, 0, &mut expected);
        let mut fallback = MirrorFallback {
            primary: (lab.url("/primary").parse().unwrap(), HeaderMap::new()),
            dest: Destination::Dir(dir.path().to_owned()),
            github_mirrors: vec![missing, ready],
            options: Options {
                max_connections: 1,
                checksum: Some(Hash {
                    algo: Algo::Sha256,
                    value: Sha256::digest(&expected).to_vec(),
                }),
                ..Options::default()
            },
        };
        let primary =
            Url::parse("https://github.com/owner/repo/releases/download/v1/file.zip").unwrap();
        let download =
            super::super::Download::spawn(primary, None, move |shared, cancel| async move {
                Ok(fallback
                    .preselect(&shared, &cancel)
                    .await?
                    .expect("ready mirror"))
            });
        let outcome = download.wait().await.unwrap();
        assert_eq!(outcome.path, dir.path().join("file.zip"));
        assert_eq!(std::fs::read(outcome.path).unwrap(), expected);
        lab.settled().await;
        assert_eq!(
            lab.log()
                .iter()
                .filter(|entry| entry.path == "/gen/1K/mirror.zip")
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn a_preselected_copy_with_the_wrong_checksum_leaves_other_mirrors_available() {
        use sha2::{Digest, Sha256};

        let lab = sdl_labserver::LabServer::start(Default::default())
            .await
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("file.zip");
        let wrong: Url = lab.url("/gen/1K/wrong.zip?seed=8").parse().unwrap();
        let right = lab.url("/gen/1K/right.zip?seed=7").parse().unwrap();
        let mut expected = vec![0; 1024];
        sdl_labserver::content::fill(7, 0, &mut expected);
        let mut fallback = MirrorFallback {
            primary: (lab.url("/primary").parse().unwrap(), HeaderMap::new()),
            dest: Destination::File(dest.clone()),
            github_mirrors: vec![wrong.clone()],
            options: Options {
                max_connections: 1,
                mirrors: vec![wrong, right],
                checksum: Some(Hash {
                    algo: Algo::Sha256,
                    value: Sha256::digest(&expected).to_vec(),
                }),
                ..Options::default()
            },
        };
        let primary =
            Url::parse("https://github.com/owner/repo/releases/download/v1/file.zip").unwrap();
        let download =
            super::super::Download::spawn(primary, None, move |shared, cancel| async move {
                assert!(fallback.preselect(&shared, &cancel).await?.is_none());
                assert!(!dest.exists());
                fallback
                    .after(
                        Err(Error::Status(reqwest::StatusCode::NOT_FOUND)),
                        shared,
                        cancel,
                    )
                    .await
            });
        let outcome = download.wait().await.unwrap();
        assert_eq!(std::fs::read(outcome.path).unwrap(), expected);
        lab.settled().await;
        assert_eq!(
            lab.log()
                .iter()
                .filter(|entry| entry.path == "/gen/1K/wrong.zip")
                .count(),
            1
        );
    }
}
