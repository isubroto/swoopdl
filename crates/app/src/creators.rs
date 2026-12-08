//! Background checks for saved video channels and image creators.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use url::Url;

pub const DEFAULT_MINUTES: u32 = 30;
const VIDEO_WINDOW: u64 = 50;
const TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    Video,
    Gallery,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub id: u64,
    pub url: Url,
    pub kind: Kind,
    pub folder: PathBuf,
    pub minutes: u32,
    pub include: String,
    pub exclude: String,
    pub enabled: bool,
    #[serde(default)]
    pub use_browser_login: bool,
    pub checked: Option<i64>,
    pub error: Option<String>,
    initialized: bool,
    seen: BTreeSet<Url>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Post {
    pub url: Url,
    pub title: String,
}

impl Profile {
    pub fn new(
        id: u64,
        address: &str,
        kind: Kind,
        folder: PathBuf,
        minutes: u32,
        include: String,
        exclude: String,
    ) -> Option<Self> {
        let mut url = web_url(address.trim())?;
        if kind == Kind::Gallery {
            let site = match host(&url) {
                "instagram.com" => "www.instagram.com",
                "x.com" | "twitter.com" => "x.com",
                _ => return None,
            };
            let path = url.path().trim_matches('/');
            let (handle, tab) = path.split_once('/').unwrap_or((path, ""));
            if handle.is_empty()
                || matches!(handle, "p" | "reel" | "stories" | "i" | "home" | "search")
                || !handle
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.'))
                || !(tab.is_empty() || site == "x.com" && tab == "media")
            {
                return None;
            }
            let path = path.to_ascii_lowercase();
            url = web_url(&format!("https://{site}/{path}"))?;
        }
        if kind == Kind::Video && matches!(host(&url), "youtube.com" | "m.youtube.com") {
            // A channel's root can list several tabs as nested playlists. Follow its Videos
            // tab by default, while respecting an explicit tab or playlist.
            let path = url.path().trim_end_matches('/');
            let tab_needed = path.rsplit_once('/').is_some_and(|(parent, last)| {
                parent.is_empty() && last.starts_with('@')
                    || matches!(parent, "/channel" | "/c" | "/user") && !last.is_empty()
            });
            if tab_needed {
                url.set_path(&format!("{path}/videos"));
            }
        }
        if !folder.is_absolute() || !(1..=10_080).contains(&minutes) {
            return None;
        }
        Some(Self {
            id,
            url,
            kind,
            folder,
            minutes,
            include,
            exclude,
            enabled: true,
            use_browser_login: false,
            checked: None,
            error: None,
            initialized: false,
            seen: Default::default(),
        })
    }

    pub fn due_at(&self) -> Option<i64> {
        self.enabled.then(|| {
            self.checked.map_or(i64::MIN, |time| {
                time.saturating_add(i64::from(self.minutes.max(1)) * 60)
            })
        })
    }

    /// Update the fields in the editor. A new source needs its own baseline.
    pub fn update(&mut self, draft: Self) {
        if self.url != draft.url || self.kind != draft.kind {
            let enabled = self.enabled;
            *self = Self { enabled, ..draft };
        } else {
            self.folder = draft.folder;
            self.minutes = draft.minutes;
            self.include = draft.include;
            self.exclude = draft.exclude;
            self.use_browser_login = draft.use_browser_login;
        }
    }

    pub fn posts(&mut self, discovered: Vec<Post>) -> Vec<Post> {
        let include = self.include.trim().to_lowercase();
        let exclude = self.exclude.trim().to_lowercase();
        let first = !std::mem::replace(&mut self.initialized, true);
        discovered
            .into_iter()
            .filter(|post| {
                if !self.seen.insert(post.url.clone()) || first {
                    return false;
                }
                let title = post.title.to_lowercase();
                title.contains(&include) && (exclude.is_empty() || !title.contains(&exclude))
            })
            .collect()
    }
}

fn host(url: &Url) -> &str {
    let host = url.host_str().unwrap_or_default();
    host.strip_prefix("www.").unwrap_or(host)
}

fn web_url(value: &str) -> Option<Url> {
    let mut url = Url::parse(value).ok()?;
    if !sdl_engine::download::is_mirror_url(&url) {
        return None;
    }
    url.set_fragment(None);
    Some(url)
}

fn video_url(value: &str) -> Option<Url> {
    let url = web_url(value)?;
    let id = match (host(&url), url.path()) {
        ("youtube.com" | "m.youtube.com", "/watch") => url
            .query_pairs()
            .find_map(|(key, value)| (key == "v").then(|| value.into_owned())),
        ("youtube.com" | "m.youtube.com", path) => path
            .strip_prefix("/shorts/")
            .or_else(|| path.strip_prefix("/live/"))
            .map(str::to_owned),
        ("youtu.be", path) => Some(path.trim_matches('/').to_owned()),
        _ => return Some(url),
    }?;
    if id.is_empty()
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return None;
    }
    web_url(&format!("https://www.youtube.com/watch?v={id}"))
}

type ResultSlot = Arc<Mutex<Option<Result<Vec<Post>, String>>>>;

pub struct Check {
    pub id: u64,
    pub kind: Kind,
    pub url: Url,
    pub use_browser_login: bool,
    slot: ResultSlot,
    cancelled: Arc<AtomicBool>,
}

impl Check {
    pub fn start(rt: &tokio::runtime::Handle, profile: &Profile) -> Self {
        let id = profile.id;
        let kind = profile.kind;
        let url = profile.url.clone();
        let use_browser_login = profile.use_browser_login;
        let slot: ResultSlot = Default::default();
        let cancelled = Arc::new(AtomicBool::new(false));
        let work_cancel = cancelled.clone();
        let (work_url, work_slot) = (url.clone(), slot.clone());
        rt.spawn_blocking(move || {
            let result = std::panic::catch_unwind(|| {
                discover(kind, &work_url, use_browser_login, || {
                    work_cancel.load(Ordering::Relaxed)
                })
            })
            .unwrap_or_else(|_| Err("Creator check stopped unexpectedly".into()));
            *work_slot.lock().unwrap() = Some(result);
        });
        Self {
            id,
            kind,
            url,
            use_browser_login,
            slot,
            cancelled,
        }
    }

    pub fn take_result(&self) -> Option<Result<Vec<Post>, String>> {
        self.slot.lock().unwrap().take()
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
}

impl Drop for Check {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn discover(
    kind: Kind,
    url: &Url,
    use_browser_login: bool,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<Post>, String> {
    if cancelled() {
        return Err("Creator check cancelled".into());
    }
    let dir = sdl_tools::tools_dir().ok_or("The tools folder is unavailable")?;
    if kind == Kind::Gallery {
        let tool = sdl_tools::gallery::installed(&dir).ok_or("Install gallery-dl in Helpers")?;
        return sdl_tools::gallery::creator_posts(&tool, url, use_browser_login, cancelled)
            .map(|items| {
                items
                    .into_iter()
                    .map(|(url, title)| Post { url, title })
                    .collect()
            })
            .map_err(|error| error.to_string());
    }
    let tool = sdl_tools::installed(&dir).ok_or("Install yt-dlp in Helpers")?;
    let listing = sdl_tools::playlist::Listing::start(
        &tool.exe,
        url.as_str(),
        &Default::default(),
        1,
        Some(VIDEO_WINDOW),
    )
    .map_err(|e| e.to_string())?;
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if cancelled() {
            return Err("Creator check cancelled".into());
        }
        let status = listing.progress();
        if status.done {
            if let Some(error) = status.error {
                return Err(error);
            }
            if status.listed > 0 && status.title.is_none() {
                return Err("Use a video channel or playlist address".into());
            }
            return Ok(listing
                .entries_from(0)
                .into_iter()
                .filter(|entry| !entry.unavailable && !entry.nested)
                .filter_map(|entry| {
                    Some(Post {
                        url: video_url(&entry.url)?,
                        title: entry.title,
                    })
                })
                .collect());
        }
        if Instant::now() >= deadline {
            return Err("Creator check timed out".into());
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_a_baseline_and_downloads_a_matching_new_post_only_once() {
        let mut profile = Profile::new(
            1,
            "https://www.youtube.com/@creator",
            Kind::Video,
            std::env::temp_dir(),
            30,
            "moon".into(),
            "short".into(),
        )
        .unwrap();
        let post = |id: &str, title: &str| Post {
            url: format!("https://www.youtube.com/watch?v={id}")
                .parse()
                .unwrap(),
            title: title.into(),
        };
        assert!(profile.posts(vec![post("old", "Old Moon")]).is_empty());
        let items = vec![
            post("old", "Old Moon"),
            post("new", "New MOON"),
            post("new", "Renamed Moon"),
            post("skip", "Short Moon"),
        ];
        assert_eq!(profile.posts(items.clone()), [post("new", "New MOON")]);
        let json = serde_json::to_string(&profile).unwrap();
        let mut restored: Profile = serde_json::from_str(&json).unwrap();
        restored.exclude.clear();
        assert!(restored.posts(items).is_empty());
    }
}
