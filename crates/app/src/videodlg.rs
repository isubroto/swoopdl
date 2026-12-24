//! Tasks → Download video from a page… (M9, ours: IDM's video panel is fed by its browser
//! module, which comes with M8). Paste a page, look it up with yt-dlp, pick a quality, choose
//! where it goes. yt-dlp is installed (verified, D-011) from here on first use, and ffmpeg (the
//! LGPL build) when the best qualities need merging. It follows the app's mode, like Add torrent.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use egui::{Pos2, Ui, pos2};
use sdl_tools::resolve::{Choice, Looked, ManifestAudio, SubChoice, Video};
use sdl_tools::video::{ALL_UPLOADERS, RecordingOptions, Subs, VideoSection};

use crate::dialogs::{Outcome, window};
use crate::winui::{self, ButtonKind, r, text};

type Slot<T> = Arc<Mutex<Option<Result<T, String>>>>;
const VIDEO_DIALOG_SIZE: [f32; 2] = [500.0, 488.0];

/// What Download Now or Later adds: a video, or a playlist's (#69).
pub enum VideoOut {
    One(Box<VideoAdd>),
    Many(Box<crate::playlistdlg::PlaylistAdd>),
}

/// What OK adds.
pub struct VideoAdd {
    pub page: url::Url,
    pub selector: String,
    pub dest: PathBuf,
    pub size: Option<u64>,
    pub start_now: bool,
    /// What the browser's request for the page carried (its button), for yt-dlp to ask the
    /// same; none for an address typed or edited here.
    pub context: sdl_ipc::Command,
    /// The subtitles to save with it (#68; none for a sound-only choice).
    pub subs: Subs,
    pub danmaku: Option<url::Url>,
    pub chapters: sdl_tools::video::ChapterOptions,
    pub recording: Option<RecordingOptions>,
    /// The Subtitles choice to remember for the next video (settings.video_subs); none when
    /// the page had no subtitles to choose from (the last real choice stays).
    pub remember: Option<Subs>,
}

/// Which helper is being installed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    YtDlp,
    Ffmpeg,
}

#[derive(Default)]
enum AudioPick {
    #[default]
    Automatic,
    None,
    All,
    Track(String),
}

impl AudioPick {
    fn choice<'a>(&self, base: &'a Choice) -> Cow<'a, Choice> {
        if let Some(audio) = &base.manifest_audio {
            let tracks = match self {
                Self::Automatic => return Cow::Borrowed(base),
                Self::None => &[][..],
                Self::All => &audio.tracks,
                Self::Track(id) => {
                    let Some(track) = audio.tracks.iter().find(|track| &track.id == id) else {
                        return Cow::Borrowed(base);
                    };
                    std::slice::from_ref(track)
                }
            };
            Cow::Owned(audio.choice(tracks))
        } else {
            Cow::Borrowed(base)
        }
    }
}

pub struct VideoDialog {
    page: String,
    /// The browser's request context for `page` as it came (VideoAdd::context).
    context: sdl_ipc::Command,
    from_browser: String,
    folder: String,
    name: String,
    lookup: Option<Slot<Looked>>,
    /// The yt-dlp and the browser's context the look-up ran with (a list is listed with them).
    looking: Option<(PathBuf, sdl_tools::proc::FromBrowser)>,
    /// The page is a playlist or a channel: its videos (#69).
    list: Option<crate::playlistdlg::PlaylistView>,
    /// Adding that many was answered Yes: Download Now (true) or Later goes ahead.
    confirmed: Option<bool>,
    install: Option<(Tool, Slot<sdl_tools::Installed>)>,
    /// The helpers found (read again when an install ends, not every frame: it reads files).
    tools: Option<Tools>,
    /// The address the choices were looked up for (an edited one needs Look up again).
    looked_up: String,
    video: Option<(Video, Vec<Choice>)>,
    chosen: usize,
    audio_pick: AudioPick,
    /// First choice shown (the list scrolls by whole rows).
    /// The choices list's scroll and selection.
    rows: winui::RowList,
    error: Option<String>,
    focused: bool,
    /// Download Now (true) or Later, once chosen.
    start_now: Option<bool>,
    /// Look the page up as soon as yt-dlp is there (opened from Add URL).
    auto_look: bool,
    /// Asking to create a missing folder.
    asking: Option<(crate::dialogs::CreateFolder, ())>,
    /// Helpers...: where yt-dlp and ffmpeg come from (#51).
    helpers: Option<crate::helpers::Programs>,
    /// The looked-up video's subtitle languages (#68) and the one chosen in the Subtitles list
    /// (0: none, then "All the uploader's" when offered, then `subs` in order).
    subs: Vec<SubChoice>,
    sub_pick: usize,
    // Swoopdl, modified 2026-12-23. Subtitle-only downloads adapted from MDM (GPL-3.0-or-later).
    before_only: Option<usize>,
    /// Put the subtitles into the video rather than beside it.
    embed: bool,
    save_danmaku: bool,
    chapters: sdl_tools::video::ChapterOptions,
    section_enabled: bool,
    section_start: String,
    section_end: String,
    recording_choices: usize,
    recording_limit: String,
    recording_advanced: bool,
    recording_refresh: String,
    recording_initial: String,
    /// The last video's choice (settings.video_subs), applied to each video looked up.
    pref: Subs,
}

#[derive(Clone)]
struct Tools {
    dir: Option<PathBuf>,
    ytdlp: Option<sdl_tools::Installed>,
    ffmpeg: Option<sdl_tools::Installed>,
    has_probe: bool,
}

/// Keep yt-dlp current: video sites change often and an old yt-dlp is the usual reason a page
/// stops working. Once per session, when the video window opens and yt-dlp is installed, the
/// newest release is fetched in the background (sdl_tools::install_latest: signed by yt-dlp's
/// developers, never older, switched atomically, the previous version kept). Quiet: a failure
/// leaves the installed version in use. A system copy is left to its package manager.
pub fn refresh_ytdlp(rt: &tokio::runtime::Handle) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static DONE: AtomicBool = AtomicBool::new(false);
    let Some(dir) = sdl_tools::tools_dir() else {
        return;
    };
    if !sdl_tools::refreshable(&dir) || DONE.swap(true, Ordering::SeqCst) {
        return;
    }
    rt.spawn(async move {
        if let Err(e) = sdl_tools::install_latest(&dir, &crate::settings::own_net(), None).await {
            eprintln!("yt-dlp update check: {e}"); // not translated: a log line
        }
    });
}

fn tools() -> Tools {
    let dir = sdl_tools::tools_dir();
    let ytdlp = dir.as_deref().and_then(sdl_tools::installed);
    let ffmpeg = dir.as_deref().and_then(sdl_tools::ffmpeg::installed);
    let has_probe = ffmpeg
        .as_ref()
        .is_some_and(|f| sdl_tools::ffmpeg::has_probe(&f.exe));
    Tools {
        dir,
        ytdlp,
        ffmpeg,
        has_probe,
    }
}

impl VideoDialog {
    pub fn new(folder: PathBuf) -> Self {
        let page = crate::clipboard_text()
            .map(|t| t.trim().to_owned())
            .filter(|t| url::Url::parse(t).is_ok_and(|u| matches!(u.scheme(), "http" | "https")))
            .unwrap_or_default();
        VideoDialog {
            page,
            context: Default::default(),
            from_browser: String::new(),
            folder: folder.display().to_string(),
            name: String::new(),
            lookup: None,
            looking: None,
            list: None,
            confirmed: None,
            install: None,
            tools: None,
            looked_up: String::new(),
            video: None,
            chosen: 0,
            audio_pick: AudioPick::default(),
            rows: Default::default(),
            error: None,
            focused: false,
            start_now: None,
            auto_look: false,
            asking: None,
            helpers: None,
            subs: Vec::new(),
            sub_pick: 0,
            before_only: None,
            embed: false,
            save_danmaku: false,
            chapters: Default::default(),
            section_enabled: false,
            section_start: "0:00".into(),
            section_end: String::new(),
            recording_choices: 0,
            recording_limit: String::new(),
            recording_advanced: false,
            recording_refresh: String::new(),
            recording_initial: String::new(),
            pref: Subs::default(),
        }
    }

    /// Offer `pref` (the last video's subtitles, settings.video_subs) for the videos looked up.
    pub fn with_subs(mut self, pref: Subs) -> Self {
        self.embed = pref.embed;
        self.pref = pref;
        self
    }

    /// Opened for `page` (Add URL was given a video's page, or the browser's button was
    /// clicked with `context`): looks it up at once.
    pub fn for_page(folder: PathBuf, page: &str, mut context: sdl_ipc::Command) -> Self {
        let own = sdl_tools::pages::video_address(page);
        // An embedded player taken to the video's own page (#359): the site that embedded it
        // isn't that page's referer, and Dailymotion refuses its own page asked with one (403).
        if own != page {
            context.referer = None;
        }
        let page = own;
        VideoDialog {
            page: page.clone(),
            from_browser: page,
            context,
            auto_look: true,
            ..Self::new(folder)
        }
    }

    /// The browser's context, while the address is still the one it came with.
    fn context(&self) -> sdl_ipc::Command {
        if self.page.trim() == self.from_browser {
            self.context.clone()
        } else {
            sdl_ipc::Command::default()
        }
    }

    /// The choices for a looked-up video: merged qualities when ffmpeg is there.
    fn set_video(&mut self, mut v: Video) {
        // No page reader for this site: the page's own title rather than a hash (#345).
        if let Some(title) = self.context.video_title.as_deref().map(str::trim)
            && !title.is_empty()
            && self.page.trim() == self.from_browser
            && sdl_tools::resolve::named_after_address(&v.title, &self.page)
        {
            v.title = title.to_owned();
        }
        let merge = self.tools.get_or_insert_with(tools).ffmpeg.is_some();
        let mut choices = if v.live && merge {
            sdl_tools::resolve::recording_choices(&v)
        } else {
            Vec::new()
        };
        self.recording_choices = choices.len();
        choices.extend(sdl_tools::resolve::choices(&v, merge));
        let mut choices = sdl_tools::resolve::with_subtitles_only(choices, &v);
        if self.context.subs_only {
            choices.retain(|c| sdl_tools::resolve::subtitles_only(&c.selector));
            if choices.is_empty() {
                self.error = Some("No subtitles available on this page".into());
                self.video = None;
                return;
            }
        }
        self.before_only = None;
        self.chosen = 0;
        self.audio_pick = AudioPick::default();
        self.save_danmaku = false;
        self.rows = Default::default();
        self.error = choices
            .is_empty()
            .then(|| crate::i18n::t("No video this can download on that page").into());
        self.subs = sdl_tools::resolve::sub_choices(&v, crate::i18n::code());
        self.sub_pick = pick_for(&self.subs, &self.pref);
        self.video = Some((v, choices));
        self.follow_subtitles_only();
        self.name_from_choice();
    }

    fn subtitles_only(&self) -> bool {
        self.chosen_quality()
            .is_some_and(|c| sdl_tools::resolve::subtitles_only(&c.selector))
    }

    fn follow_subtitles_only(&mut self) {
        if !self.subtitles_only() {
            if let Some(old) = self.before_only.take() {
                self.sub_pick = old;
            }
        } else if self.before_only.is_none() {
            self.before_only = Some(self.sub_pick);
            if self.sub_pick == 0 {
                let spoken = self.video.as_ref().and_then(|(v, _)| v.language.as_deref());
                if let Some(track) =
                    sdl_tools::resolve::subs_only_pick(&self.subs, crate::i18n::code(), spoken)
                {
                    self.sub_pick = 1
                        + usize::from(all_offered(&self.subs))
                        + self
                            .subs
                            .iter()
                            .position(|s| s == track)
                            .unwrap_or_default();
                }
            }
        }
    }

    fn recording_selected(&self) -> bool {
        self.video.is_some() && self.chosen < self.recording_choices
    }

    fn recording_has_playlist_controls(&self) -> bool {
        self.video
            .as_ref()
            .and_then(|(_, choices)| choices.get(self.chosen))
            .is_none_or(|choice| {
                sdl_tools::resolve::recording_has_playlist_controls(&choice.selector)
            })
    }

    fn recording_options(&self) -> Option<RecordingOptions> {
        let (refresh, initial) =
            if self.recording_has_playlist_controls() && self.recording_advanced {
                (
                    self.recording_refresh.as_str(),
                    self.recording_initial.as_str(),
                )
            } else {
                ("", "")
            };
        RecordingOptions::parse(&self.recording_limit, refresh, initial)
    }

    /// The Subtitles list's choice as yt-dlp is asked for it.
    fn chosen_subs(&self) -> Subs {
        let embed = self.embed;
        let all = all_offered(&self.subs);
        match self.sub_pick {
            0 => Subs {
                embed,
                ..Default::default()
            },
            1 if all => Subs {
                langs: vec![ALL_UPLOADERS.into()],
                automatic: false,
                embed,
            },
            i => match self.subs.get(i - 1 - usize::from(all)) {
                Some(c) => Subs {
                    langs: vec![c.code.clone()],
                    automatic: c.automatic,
                    embed,
                },
                None => Subs {
                    embed,
                    ..Default::default()
                },
            },
        }
    }

    fn section(&self) -> Option<VideoSection> {
        let section = VideoSection::parse(&self.section_start, &self.section_end)?;
        let duration = self.video.as_ref().and_then(|(video, _)| video.duration);
        if duration.is_some_and(|duration| {
            duration.is_finite() && duration > 0.0 && section.end_seconds() > duration
        }) {
            return None;
        }
        Some(section)
    }

    /// A looked-up video with subtitles in four languages, without yt-dlp or the network
    /// (`/show video-subs`: the window's check in every language, its screenshots).
    pub fn show_sample(&mut self) {
        const SAMPLE: &str = r#"{"title": "A conference talk about download managers, recorded in Lisbon",
            "duration": 1830, "language": "en", "formats": [
            {"format_id": "140", "ext": "m4a", "vcodec": "none", "acodec": "mp4a", "filesize": 29000000},
            {"format_id": "18", "ext": "mp4", "height": 360, "vcodec": "avc1", "acodec": "mp4a", "filesize": 61000000},
            {"format_id": "137", "ext": "mp4", "height": 1080, "vcodec": "avc1", "acodec": "none", "filesize": 412000000}],
            "subtitles": {"de": [{"name": "German"}], "pt-PT": [{"name": "Portuguese (Portugal)"}],
                "ar": [{"name": "Arabic"}]},
            "automatic_captions": {"en-orig": [{"name": "English (Original)"}], "en": [{"name": "English"}]}}"#;
        if let Some(v) = sdl_tools::resolve::parse(SAMPLE.as_bytes()) {
            self.page = "https://video.example/talk".into();
            self.looked_up = self.page.clone();
            self.auto_look = false;
            self.set_video(v);
        }
    }

    /// A page like YouTube's when yt-dlp has no JavaScript runtime (#351): videos and sound
    /// apart, nothing carrying both (`/show video-adaptive`).
    pub fn show_sample_adaptive(&mut self) {
        const SAMPLE: &str = r#"{"title": "A conference talk about download managers, recorded in Lisbon",
            "duration": 1830, "language": "en", "formats": [
            {"format_id": "140", "ext": "m4a", "vcodec": "none", "acodec": "mp4a", "filesize": 29000000},
            {"format_id": "137", "ext": "mp4", "height": 1080, "vcodec": "avc1", "acodec": "none", "filesize": 412000000},
            {"format_id": "136", "ext": "mp4", "height": 720, "vcodec": "avc1", "acodec": "none", "filesize": 201000000}]}"#;
        if let Some(v) = sdl_tools::resolve::parse(SAMPLE.as_bytes()) {
            self.page = "https://video.example/talk".into();
            self.looked_up = self.page.clone();
            self.auto_look = false;
            self.set_video(v);
        }
    }

    /// A listed playlist, as [`crate::playlistdlg::PlaylistView::sample`] makes it, its quality
    /// the one at position `pick` (`/show video-playlist:7`).
    pub fn show_sample_list(&mut self, pick: &str) {
        self.page = "https://video.example/playlist".into();
        self.looked_up = self.page.clone();
        self.auto_look = false;
        self.list = Some(crate::playlistdlg::PlaylistView::sample(pick));
    }

    /// The sample's choice whose label starts with `prefix` (any case), chosen and scrolled into
    /// view (`/show video-subs:flac`: a screenshot of a choice below the list's first rows).
    pub fn pick(&mut self, prefix: &str) {
        let prefix = prefix.to_lowercase();
        let found = self.video.as_ref().and_then(|(_, choices)| {
            choices.iter().position(|c| {
                let label = c.label.to_lowercase();
                label.starts_with(&prefix)
                    || label
                        .strip_prefix("audio only ")
                        .is_some_and(|l| l.starts_with(&prefix))
            })
        });
        if let Some(i) = found {
            self.chosen = i;
            // The list shows 8 rows.
            self.rows.show_row(i, 8);
            self.name_from_choice();
        }
    }

    /// Helpers..., as its button does (`/show video-helpers`).
    pub fn open_helpers(&mut self) {
        if self.helpers.is_none() {
            self.helpers = Some(crate::helpers::Programs::new());
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, rt: &tokio::runtime::Handle) -> Outcome<VideoOut> {
        // Results from the background work.
        let looked = self.lookup.as_ref().and_then(|s| s.lock().unwrap().take());
        if let Some(res) = looked {
            self.lookup = None;
            match res {
                Ok(Looked::Video(v)) => self.set_video(v),
                Ok(Looked::List(_)) if self.context.subs_only => {
                    self.error = Some("Open a single video to save subtitles".into());
                }
                Ok(Looked::List(l)) => {
                    if let Some((exe, browser)) = self.looking.take() {
                        self.list = Some(crate::playlistdlg::PlaylistView::start(
                            &exe,
                            &self.looked_up,
                            browser,
                            l,
                        ));
                    }
                }
                Err(e) => {
                    // Whose cookies the look-up had (#229): the extension's, or (none came) the
                    // browser's Options names, or none.
                    let sent = self.looking.as_ref().is_some_and(|(_, b)| {
                        b.cookies.as_deref().is_some_and(|c| !c.trim().is_empty())
                    });
                    let store = (!sent).then(sdl_tools::proc::browser_cookies).flatten();
                    self.error = Some(lookup_error(&e, sent, store.as_ref()));
                }
            }
        }
        let installed = self
            .install
            .as_ref()
            .and_then(|(t, s)| s.lock().unwrap().take().map(|r| (*t, r)));
        if let Some((tool, res)) = installed {
            self.install = None;
            self.tools = None;
            match res {
                Err(e) => {
                    let what = if tool == Tool::YtDlp {
                        "yt-dlp"
                    } else {
                        "ffmpeg"
                    };
                    self.error = Some(crate::i18n::fmt(
                        // i18n: an error: {what} = a helper program (yt-dlp, ffmpeg), {error} = why
                        crate::i18n::t("{what} could not be installed: {error}"),
                        &[("what", what), ("error", &e)],
                    ));
                }
                // With ffmpeg the qualities that need merging appear.
                Ok(_) if tool == Tool::Ffmpeg => {
                    if let Some((v, _)) = self.video.take() {
                        self.set_video(v);
                    }
                }
                Ok(_) => {}
            }
        }
        // A playlist's question before adding many (#69): Yes goes ahead in the window's frame.
        if let Some(list) = &mut self.list
            && let Some(now) = list.answer(ctx)
        {
            self.confirmed = Some(now);
            ctx.request_repaint();
        }
        let out = window(
            ctx,
            "video-page",
            "Download video from a page",
            crate::dialogs::fluent_shell_size(VIDEO_DIALOG_SIZE),
            false,
            winui::BG(),
            |ui, o| {
                let o = crate::dialogs::fluent_shell_origin(
                    ui,
                    o,
                    VIDEO_DIALOG_SIZE,
                    "Download video from a page",
                    "Find a video, choose its quality and save location",
                );
                self.body(ui, o, rt)
            },
        );
        // Helpers... open: on Close, the helpers are read again (another program, or SDL's own).
        if let Some(h) = &mut self.helpers
            && !matches!(h.show(ctx, rt), Outcome::Open)
        {
            self.helpers = None;
            self.tools = None;
            if let Some((v, _)) = self.video.take() {
                self.set_video(v);
            }
        }
        let folder = crate::dialogs::resolve_path(&self.folder);
        let out = crate::dialogs::ensure_folder(ctx, &mut self.asking, out, &folder);
        // A playlist's videos, each its own download.
        if let (Some(list), Outcome::Done(())) = (&self.list, &out) {
            let merge = self.tools.as_ref().is_some_and(|t| t.ffmpeg.is_some());
            let start_now = self.start_now.unwrap_or(true);
            return Outcome::Done(VideoOut::Many(Box::new(list.add(
                &folder,
                merge,
                start_now,
                &self.context(),
            ))));
        }
        match out {
            Outcome::Open => Outcome::Open,
            Outcome::Closed => Outcome::Closed,
            Outcome::Done(()) => {
                let (Some((video, choices)), Ok(page)) =
                    (&self.video, url::Url::parse(self.page.trim()))
                else {
                    return Outcome::Closed;
                };
                let c = &*self
                    .audio_pick
                    .choice(&choices[self.chosen.min(choices.len() - 1)]);
                let name = sdl_engine::naming::sanitize(self.name.trim());
                let chosen = self.chosen_subs();
                if self.subtitles_only() && chosen.langs.is_empty() {
                    return Outcome::Open;
                }
                let recording = if self.recording_selected() {
                    let Some(options) = self.recording_options() else {
                        return Outcome::Open;
                    };
                    Some(options)
                } else {
                    None
                };
                let ffmpeg = self
                    .tools
                    .as_ref()
                    .is_some_and(|tools| tools.ffmpeg.is_some());
                let mut chapters =
                    if recording.is_none() && ffmpeg && sdl_tools::resolve::holds_chapters(c) {
                        self.chapters
                    } else {
                        Default::default()
                    };
                chapters.remove_sponsors &=
                    self.tools.as_ref().is_some_and(|tools| tools.has_probe);
                if recording.is_none()
                    && !self.subtitles_only()
                    && self.section_enabled
                    && ffmpeg
                    && !sdl_tools::resolve::is_audio(c)
                {
                    let Some(section) = self.section() else {
                        return Outcome::Open;
                    };
                    chapters = sdl_tools::video::ChapterOptions {
                        section: Some(section),
                        ..Default::default()
                    };
                }
                let cuts_timeline = chapters.section.is_some() || chapters.remove_sponsors;
                Outcome::Done(VideoOut::One(Box::new(VideoAdd {
                    page,
                    selector: c.selector.clone(),
                    dest: crate::dialogs::resolve_path(&self.folder).join(name),
                    size: c.size.filter(|_| chapters.section.is_none()),
                    start_now: self.start_now.unwrap_or(true),
                    context: self.context(),
                    // Into the video only where its file type holds them (and with ffmpeg,
                    // which VideoJob checks).
                    subs: if recording.is_some() || cuts_timeline || sdl_tools::resolve::is_audio(c)
                    {
                        Subs::default()
                    } else {
                        Subs {
                            embed: chosen.embed && sdl_tools::resolve::holds_subtitles(c),
                            ..chosen.clone()
                        }
                    },
                    danmaku: video.danmaku.clone().filter(|_| {
                        self.save_danmaku
                            && !self.subtitles_only()
                            && recording.is_none()
                            && !video.live
                            && !cuts_timeline
                            && !sdl_tools::resolve::is_audio(c)
                    }),
                    chapters,
                    recording,
                    remember: (!self.subtitles_only()
                        && recording.is_none()
                        && !cuts_timeline
                        && !self.subs.is_empty())
                    .then_some(chosen),
                })))
            }
        }
    }

    /// The Save to folder: the one a playlist's own folder goes under, too.
    pub fn save_folder(&self) -> PathBuf {
        crate::dialogs::resolve_path(&self.folder)
    }

    fn name_from_choice(&mut self) {
        self.follow_subtitles_only();
        if let Some((v, choices)) = &self.video
            && let Some(c) = choices.get(self.chosen)
        {
            let stem = sdl_engine::naming::sanitize(&v.title);
            self.name = format!("{stem}.{}", self.audio_pick.choice(c).ext);
        }
    }

    fn chosen_quality(&self) -> Option<Cow<'_, Choice>> {
        let (_, choices) = self.video.as_ref()?;
        Some(self.audio_pick.choice(choices.get(self.chosen)?))
    }

    fn manifest_audio(&self) -> Option<&ManifestAudio> {
        let (_, choices) = self.video.as_ref()?;
        choices.get(self.chosen)?.manifest_audio.as_ref()
    }

    /// Install a helper in the background.
    fn install(
        &mut self,
        tool: Tool,
        dir: PathBuf,
        rt: &tokio::runtime::Handle,
        ctx: &egui::Context,
    ) {
        let slot: Slot<sdl_tools::Installed> = Arc::new(Mutex::new(None));
        let (out, ctx) = (slot.clone(), ctx.clone());
        let net = crate::settings::own_net();
        rt.spawn(async move {
            let res = match tool {
                Tool::YtDlp => sdl_tools::install_latest(&dir, &net, None).await,
                Tool::Ffmpeg => sdl_tools::ffmpeg::install_latest(&dir, &net, None).await,
            };
            *out.lock().unwrap() = Some(res.map_err(|e| crate::errors::tools(&e)));
            ctx.request_repaint();
        });
        self.install = Some((tool, slot));
        self.error = None;
    }

    fn body(&mut self, ui: &mut Ui, o: Pos2, rt: &tokio::runtime::Handle) -> Outcome<()> {
        let p = ui.painter().clone();
        let Tools {
            dir,
            ytdlp,
            ffmpeg,
            has_probe,
        } = self.tools.get_or_insert_with(tools).clone();
        text(
            &p,
            o.x + 11.0,
            o.y + 21.0,
            crate::i18n::t("Page address"),
            winui::TEXT(),
        );
        // Look up is as wide as its label in this language (#172); the address ends 8 px before.
        let (look_x, look_w) =
            winui::buttons_to_right(&p, 489.0, 8.0, &[("Look up", 90.0)], 160.0)[0];
        let edit = winui::edit(
            ui,
            r(o, 11.0, 28.0, look_x - 8.0 - 11.0, 21.0),
            &mut self.page,
            true,
            false,
        );
        if !self.focused {
            edit.request_focus();
            self.focused = true;
        }
        let busy = self.lookup.is_some() || self.install.is_some();
        let page_ok =
            url::Url::parse(self.page.trim()).is_ok_and(|u| matches!(u.scheme(), "http" | "https"));
        let can_look = page_ok && !busy && ytdlp.is_some();
        let look = winui::button(
            ui,
            r(o, look_x, 28.0, look_w, 21.0),
            "Look up",
            if can_look {
                ButtonKind::Default
            } else {
                ButtonKind::Disabled
            },
            false,
            None,
        )
        .clicked()
            || (edit.has_focus()
                && can_look
                && winui::enter_pressed(ui)
                && winui::take_key(ui, egui::Key::Enter));
        // Opened for a page: look it up as soon as yt-dlp is there.
        let look = look || (can_look && std::mem::take(&mut self.auto_look));
        if look
            && can_look
            && let Some(tool) = &ytdlp
        {
            // A typed or pasted address too (#359); the box shows what is looked up.
            self.page = sdl_tools::pages::video_address(self.page.trim());
            let slot: Slot<Looked> = Arc::new(Mutex::new(None));
            let (out, exe, page, ctx, rt) = (
                slot.clone(),
                tool.exe.clone(),
                self.page.trim().to_owned(),
                ui.ctx().clone(),
                rt.clone(),
            );
            let browser = from_browser(&self.context());
            self.looking = Some((exe.clone(), browser.clone()));
            std::thread::spawn(move || {
                let mut res =
                    sdl_tools::resolve::look_up(&exe, &page, &browser).map_err(|e| e.to_string());
                // A plain file: yt-dlp doesn't say its size, its server does (#320).
                if let Ok(Looked::Video(v)) = &mut res
                    && v.needs_size()
                    && let Some(size) = direct_size(&rt, &page, &browser)
                {
                    v.set_size(size);
                }
                *out.lock().unwrap() = Some(res);
                ctx.request_repaint();
            });
            self.lookup = Some(slot);
            self.looked_up = self.page.trim().to_owned();
            self.video = None;
            self.section_enabled = false;
            self.section_start = "0:00".into();
            self.section_end.clear();
            // A list being listed stops (dropped).
            self.list = None;
            self.error = None;
        }

        // The status line: a helper missing or installing / looking up / the title.
        let line_y = o.y + 70.0;
        let installing = self.install.as_ref().map(|(t, _)| *t);
        let offer = match (&ytdlp, &ffmpeg) {
            (None, _) => Some((
                Tool::YtDlp,
                // i18n: button: download and install the yt-dlp program
                crate::i18n::mark("Install yt-dlp"),
                crate::i18n::t(
                    "Video lookups use yt-dlp (about 23 MB, checked against its signature).",
                ),
            )),
            // SDL installs ffmpeg on Windows only (its builds are Windows ones); elsewhere the
            // system's package manager has it, and the note says so instead of a button.
            (Some(_), None) if cfg!(windows) => Some((
                Tool::Ffmpeg,
                // i18n: button: download and install the ffmpeg program
                crate::i18n::mark("Install ffmpeg"),
                crate::i18n::t("The best qualities, MP3, Opus and FLAC need ffmpeg (about 80 MB)."),
            )),
            (Some(_), None) => Some((
                Tool::Ffmpeg,
                "",
                // i18n: in Download video, on macOS and Linux (no button: the system installs it)
                crate::i18n::t(
                    "The best qualities, MP3, Opus and FLAC need ffmpeg: install it with your system's package manager (or Homebrew).",
                ),
            )),
            _ => None,
        };
        // The Install button, as wide as its label in this language, and the status line up to
        // 9 px before it (to the window's edge without one).
        let install_at = offer
            .as_ref()
            .filter(|(_, label, _)| !label.is_empty() && installing.is_none())
            .map(|(_, label, _)| {
                winui::buttons_to_right(&p, 489.0, 8.0, &[(label, 90.0)], 200.0)[0]
            });
        let status_right = install_at.map_or(489.0, |(x, _)| x - 9.0);
        // #351: a page whose better videos need ffmpeg says so in place of its title (still in
        // File name): YouTube without a JavaScript runtime leaves nothing but the sound to offer
        // here, and the list alone gives no reason.
        let merge_note = self
            .video
            .as_ref()
            .filter(|(v, _)| ffmpeg.is_none() && sdl_tools::resolve::needs_merging(v))
            .and(offer.as_ref())
            .map(|(_, _, msg)| *msg);
        if let Some(t) = installing {
            crate::torrentdlg::spinner(ui, pos2(o.x + 18.0, line_y - 4.0), 6.0);
            let msg = if t == Tool::YtDlp {
                crate::i18n::t("Downloading and verifying yt-dlp...")
            } else {
                crate::i18n::t("Downloading and verifying ffmpeg (about 80 MB)...")
            };
            text(&p, o.x + 31.0, line_y, msg, winui::TEXT());
        } else if self.lookup.is_some() {
            crate::torrentdlg::spinner(ui, pos2(o.x + 18.0, line_y - 4.0), 6.0);
            text(
                &p,
                o.x + 31.0,
                line_y,
                crate::i18n::t("Looking the page up..."),
                winui::TEXT(),
            );
        } else if self.list.is_some() {
            // The list draws its own (PlaylistView::middle).
        } else if let Some(msg) = merge_note {
            winui::fit(
                ui,
                &p,
                o.x + 11.0,
                line_y,
                msg,
                winui::MUTED(),
                o.x + status_right,
                "video-offer",
            );
        } else if let Some((v, _)) = &self.video {
            let (rect, cut) = winui::text_fit(
                &p,
                o.x + 11.0,
                line_y,
                &v.title,
                winui::TEXT(),
                o.x + status_right,
            );
            if cut {
                winui::full_on_hover(ui, rect, "video-title", &v.title);
            }
        } else if let Some((_, _, msg)) = offer {
            winui::fit(
                ui,
                &p,
                o.x + 11.0,
                line_y,
                msg,
                winui::MUTED(),
                o.x + status_right,
                "video-offer",
            );
        }
        if let Some((tool, label, _)) = offer
            && let Some((x, w)) = install_at
            && winui::button(
                ui,
                r(o, x, 57.0, w, 21.0),
                label,
                ButtonKind::Normal,
                false,
                None,
            )
            .clicked()
            && let Some(dir) = dir.clone()
        {
            self.install(tool, dir, rt, ui.ctx());
        }
        // An error too long for its line, with no choices below it: read whole in their place.
        let error_in_list = self.video.is_none()
            && self.list.is_none()
            && self
                .error
                .as_ref()
                .is_some_and(|e| winui::text_width(&p, e) > 478.0);
        if let Some(e) = self.error.as_ref().filter(|_| !error_in_list) {
            let (rect, cut) =
                winui::text_fit(&p, o.x + 11.0, o.y + 86.0, e, winui::ERROR(), o.x + 489.0);
            if cut {
                winui::full_on_hover(ui, rect, "video-error", e);
            }
        } else if self
            .video
            .as_ref()
            .and_then(|(_, c)| c.get(self.chosen))
            .is_some_and(|c| c.selector == sdl_tools::resolve::FLAC)
        {
            // The honest word on FLAC (#70): the site's sound is compressed with losses already.
            winui::fit(
                ui,
                &p,
                o.x + 11.0,
                o.y + 86.0,
                // i18n: a note in Download video while FLAC is chosen: FLAC keeps the site's (already lossy) sound exactly, it can't make it better, the file is only bigger
                crate::i18n::t(
                    "FLAC keeps the sound exactly, but it can't add quality the site's sound doesn't have: the file is only bigger.",
                ),
                winui::MUTED(),
                o.x + 489.0,
                "video-flac",
            );
        }

        // A playlist's or a channel's videos (#69), or the video's choices.
        if let Some(list) = &mut self.list {
            // The status line stops short of an Install button beside it.
            list.middle(ui, o, installing.is_none().then_some(status_right));
        } else {
            // The choices: the shared row list.
            let choices = self.video.as_ref().map_or(&[][..], |(_, c)| c.as_slice());
            let audio_row = choices.iter().any(|choice| choice.manifest_audio.is_some());
            let list = r(o, 11.0, 94.0, 478.0, if audio_row { 122.0 } else { 150.0 });
            let mut picked = None;
            self.rows.selected = Some(self.chosen).filter(|c| *c < choices.len());
            // i18n: what a screen reader calls the list of a video's formats (1080p, 720p, audio only…)
            self.rows.name = crate::i18n::t("Quality");
            let ev = winui::row_list(
                ui,
                "video-choices",
                list,
                choices.len(),
                17.0,
                &mut self.rows,
                |ui, clip, i, row, look| {
                    let c = self.audio_pick.choice(&choices[i]);
                    // The icon of the file this choice gives, then the format ("1080p mp4, 60
                    // fps", left to right); its size at the trailing edge.
                    let file = format!("video.{}", c.ext);
                    let kind = crate::fileicons::Kind::File(&file);
                    crate::fileicons::paint_at(
                        ui,
                        clip,
                        kind,
                        pos2(row.left() + 4.0, row.top()),
                        16.0,
                    );
                    let label = choice_label(&c.label);
                    let x = row.left() + 4.0 + crate::fileicons::INDENT;
                    text(clip, x, row.top() + 12.0, &label, look.ink);
                    let size = c
                        .size
                        // i18n: the video's file size is not known
                        .map_or(
                            crate::i18n::t("size unknown").into(),
                            crate::dialogs::dialog_size,
                        );
                    // Read as the format and its size (#95: the choices were blank to a screen reader
                    // and alike to UI Automation), in the user's language, as drawn.
                    look.name = format!("{label}, {size}");
                    winui::text_right(clip, row.right() - 6.0, row.top() + 12.0, &size, look.ink);
                },
            );
            if ev.focused
                && self.rows.type_to(ui, "video-choices", choices.len(), |i| {
                    choices[i].label.clone()
                })
            {
                picked = self.rows.selected;
            }
            if let Some(i) = ev.picked {
                picked = Some(i);
            }
            if let Some(i) = picked {
                self.chosen = i;
                self.name_from_choice();
            }
            // Wrapped in the empty list (#317).
            if let Some(e) = self.error.as_ref().filter(|_| error_in_list) {
                winui::paragraph(
                    &p.with_clip_rect(list),
                    list.left() + 8.0,
                    list.top() + 18.0,
                    e,
                    winui::ERROR(),
                    list.right() - 8.0,
                    16.0,
                );
            }
        }

        // The labels before the boxes: a column as wide as the longest of them in this
        // language (German's "Speichern unter" is past the English 59 px), up to 150 px, the
        // boxes after it; longer still, a label is cut and shown whole on hover.
        let labels = [
            crate::i18n::t("Save to"),
            if self.list.is_some() {
                // i18n: label before the quality chosen for all of a playlist's videos
                crate::i18n::t("Quality")
            } else {
                crate::i18n::t("File name")
            },
            // i18n: label before the list of a video's subtitle languages
            crate::i18n::t("Subtitles"),
            self.manifest_audio()
                .map_or("", |_| crate::i18n::t("Audio track")),
        ];
        let widest = labels
            .iter()
            .map(|l| winui::text_width(&p, l))
            .fold(0.0, f32::max);
        let bx = (11.0 + widest + 6.0).clamp(70.0, 150.0);
        let label = |ui: &Ui, y: f32, s: &str, color| {
            winui::fit(
                ui,
                &p,
                o.x + 11.0,
                o.y + y,
                s,
                color,
                o.x + bx - 5.0,
                ("video-label", y as i32),
            );
        };
        if let Some(audio) = self.manifest_audio() {
            label(ui, 237.0, labels[3], winui::TEXT());
            if let Some(pick) = self.audio_row(ui, r(o, bx, 224.0, 489.0 - bx, 21.0), audio) {
                let old_ext = self.chosen_quality().map(|c| c.ext.clone());
                self.audio_pick = pick;
                if let Some(new_ext) = self.chosen_quality().map(|c| c.ext.clone())
                    && old_ext.as_deref() != Some(&new_ext)
                    && Path::new(&self.name)
                        .extension()
                        .and_then(|ext| ext.to_str())
                        == old_ext.as_deref()
                {
                    self.name = Path::new(&self.name)
                        .with_extension(new_ext)
                        .to_string_lossy()
                        .into_owned();
                }
            }
        }
        label(ui, 266.0, labels[0], winui::TEXT());
        winui::edit(
            ui,
            r(o, bx, 253.0, 459.0 - bx, 21.0),
            &mut self.folder,
            true,
            false,
        );
        if winui::button(
            ui,
            r(o, 467.0, 253.0, 22.0, 21.0),
            "...",
            ButtonKind::Normal,
            false,
            None,
        )
        .clicked()
        {
            let from = self.folder.clone();
            winui::start_pick(ui.ctx(), "video-folder", move || {
                rfd::FileDialog::new().set_directory(from).pick_folder()
            });
        }
        if let Some(d) = winui::picked(ui.ctx(), "video-folder") {
            self.folder = d.display().to_string();
        }
        label(ui, 297.0, labels[1], winui::TEXT());
        let mut invalid_section = false;
        let recording = self.recording_selected();
        let live = self.video.as_ref().is_some_and(|(v, _)| v.live);
        if let Some(list) = &mut self.list {
            // One quality for every video; their names are their titles (no subtitles).
            list.quality_row(ui, r(o, bx, 284.0, 489.0 - bx, 21.0), ffmpeg.is_some());
        } else {
            winui::edit(
                ui,
                r(o, bx, 284.0, 489.0 - bx, 21.0),
                &mut self.name,
                true,
                false,
            );
        }
        if recording {
            invalid_section = self.recording_controls(ui, o);
        } else if self.list.is_none() {
            let choice = self.chosen_quality();
            let has_picture = choice.as_deref().is_some_and(|choice| {
                !sdl_tools::resolve::is_audio(choice)
                    && !sdl_tools::resolve::subtitles_only(&choice.selector)
            });
            let sections_available = ffmpeg.is_some() && has_picture;
            let chapters_available = ffmpeg.is_some()
                && choice
                    .as_deref()
                    .is_some_and(sdl_tools::resolve::holds_chapters);
            let cutting_section = self.section_enabled && sections_available;
            let cuts_timeline =
                cutting_section || chapters_available && has_probe && self.chapters.remove_sponsors;
            let on = self.subtitles_row(ui, o, bx, ffmpeg.is_some(), cuts_timeline);
            let shade = if on {
                winui::TEXT()
            } else {
                winui::TEXT_DISABLED()
            };
            label(ui, 328.0, labels[2], shade);
            let chapters_available = chapters_available && !cutting_section;
            let mut embed = self.chapters.embed && chapters_available;
            let mut sponsors = self.chapters.sponsorblock && chapters_available;
            let removal_available = chapters_available && has_probe;
            let mut remove = self.chapters.remove_sponsors && removal_available;
            winui::checkbox_until(
                ui,
                pos2(o.x + 11.0, o.y + 350.0),
                &mut embed,
                "Embed chapters",
                chapters_available,
                Some(o.x + 238.0),
            );
            let sponsor = winui::checkbox_until(
                ui,
                pos2(o.x + 250.0, o.y + 350.0),
                &mut sponsors,
                "Mark sponsors with SponsorBlock",
                chapters_available,
                Some(o.x + 489.0),
            );
            let sponsor = sponsor.on_hover_text(crate::i18n::t(
                "Checks SponsorBlock for sponsor timestamps and adds chapter markers.",
            ));
            let remove_response = winui::checkbox_until(
                ui,
                pos2(o.x + 11.0, o.y + 377.0),
                &mut remove,
                "Remove sponsors with SponsorBlock",
                removal_available,
                Some(o.x + 238.0),
            )
            .on_hover_text(crate::i18n::t(
                "Cuts sponsor segments reported by SponsorBlock from the saved video.",
            ));
            let remove_response = winui::why_disabled(
                remove_response,
                chapters_available && !has_probe,
                "This needs ffprobe beside ffmpeg",
            );
            if chapters_available {
                if sponsor.clicked() && sponsors {
                    remove = false;
                }
                if remove_response.clicked() && remove {
                    sponsors = false;
                }
                self.chapters.embed = embed;
                self.chapters.sponsorblock = sponsors;
                self.chapters.remove_sponsors = remove;
            }
            let mut section = cutting_section;
            let section_checkbox = winui::checkbox_until(
                ui,
                pos2(o.x + 250.0, o.y + 377.0),
                &mut section,
                "Save a section",
                sections_available,
                Some(o.x + 489.0),
            );
            if sections_available {
                self.section_enabled = section;
            }
            winui::why_disabled(section_checkbox, ffmpeg.is_none(), "This needs ffmpeg");
            if section {
                let captions = [crate::i18n::t("Start time"), crate::i18n::t("End time")];
                for (index, (caption, value)) in captions
                    .into_iter()
                    .zip([&mut self.section_start, &mut self.section_end])
                    .enumerate()
                {
                    let x = 11.0 + 239.0 * index as f32;
                    winui::fit(
                        ui,
                        &p,
                        o.x + x,
                        o.y + 415.0,
                        caption,
                        winui::TEXT(),
                        o.x + x + 98.0,
                        ("section-label", index),
                    );
                    winui::edit(ui, r(o, x + 104.0, 402.0, 125.0, 21.0), value, true, false);
                }
                invalid_section = self.section().is_none();
                let message = if invalid_section {
                    crate::i18n::t(
                        "Enter increasing times within the video, such as 0:30 and 1:15.",
                    )
                } else {
                    crate::i18n::t("Chapter and subtitle options are unavailable for sections.")
                };
                winui::fit(
                    ui,
                    &p,
                    o.x + 11.0,
                    o.y + 439.0,
                    message,
                    if invalid_section {
                        winui::ERROR()
                    } else {
                        winui::MUTED()
                    },
                    o.x + 489.0,
                    "section-help",
                );
            } else if self.chapters.remove_sponsors && chapters_available {
                winui::fit(
                    ui,
                    &p,
                    o.x + 11.0,
                    o.y + 415.0,
                    crate::i18n::t("Subtitle downloads are unavailable with sponsor removal."),
                    winui::MUTED(),
                    o.x + 489.0,
                    "sponsor-removal-help",
                );
            } else if !live
                && !self.subtitles_only()
                && self
                    .video
                    .as_ref()
                    .is_some_and(|(v, _)| v.danmaku.is_some())
            {
                winui::checkbox_until(
                    ui,
                    pos2(o.x + 11.0, o.y + 405.0),
                    &mut self.save_danmaku,
                    "Save Bilibili danmaku (XML)",
                    has_picture,
                    Some(o.x + 489.0),
                )
                .on_hover_text(crate::i18n::t(
                    "Save the original timed comments beside the full video.",
                ));
            }
            if live && !cutting_section {
                winui::fit(
                    ui,
                    &p,
                    o.x + 11.0,
                    o.y + 439.0,
                    crate::i18n::t("Recording controls are unavailable for this format."),
                    winui::MUTED(),
                    o.x + 489.0,
                    "live-format-help",
                );
            }
        }

        // The choices belong to the address looked up: an edited address is looked up first
        // (it downloaded the new page with the old one's format and name).
        let stale =
            (self.video.is_some() || self.list.is_some()) && self.page.trim() != self.looked_up;
        let listing = self.list.as_ref().is_some_and(|l| l.listing());
        let chosen = match &self.list {
            Some(l) => l.chosen() > 0 && !listing,
            None => {
                self.video.as_ref().is_some_and(|(_, c)| !c.is_empty())
                    && !self.name.trim().is_empty()
            }
        };
        let ready = chosen
            && (!self.subtitles_only() || self.sub_pick > 0)
            && !busy
            && !stale
            && !invalid_section;
        let now_label = if recording {
            crate::i18n::mark("Record now")
        } else {
            crate::i18n::mark("Download Now")
        };
        let kind = |default: bool| match (ready, default) {
            (false, _) => ButtonKind::Disabled,
            (true, true) => ButtonKind::Default,
            (true, false) => ButtonKind::Normal,
        };
        // The bottom row, each button as wide as its label in this language (#172): Helpers at the
        // left, as wide as the room before Download Now allows.
        let [now_at, later_at, cancel_at] = winui::buttons_to_right(
            &p,
            489.0,
            8.0,
            &[(now_label, 105.0), ("Later", 73.0), ("Cancel", 73.0)],
            160.0,
        )[..] else {
            unreachable!("three buttons")
        };
        let helpers_at = winui::buttons_from_left(
            &p,
            11.0,
            8.0,
            &[("Helpers...", 90.0)],
            now_at.0 - 8.0 - 11.0,
        )[0];
        // Where yt-dlp and ffmpeg come from: SDL's own copies or the person's (#51).
        if winui::button(
            ui,
            r(o, helpers_at.0, 455.0, helpers_at.1, 21.0),
            // i18n: button in Download video: where SDL takes yt-dlp and ffmpeg from
            "Helpers...",
            ButtonKind::Normal,
            false,
            None,
        )
        .clicked()
        {
            self.open_helpers();
        }
        let now = winui::button(
            ui,
            r(o, now_at.0, 455.0, now_at.1, 21.0),
            now_label,
            kind(true),
            false,
            None,
        );
        // i18n: why Download Now is greyed: the page address was changed after the look-up
        let now = winui::why_disabled(now, stale, "Look up the new address first");
        // i18n: why Download Now is greyed: a playlist's videos are still being listed
        let now = winui::why_disabled(now, listing, "Wait for the list, or stop listing").clicked()
            || (ready && winui::enter_pressed(ui));
        let later = winui::button(
            ui,
            r(o, later_at.0, 455.0, later_at.1, 21.0),
            // i18n: button: add it now, start downloading later
            "Later",
            kind(false),
            false,
            None,
        )
        .clicked();
        let cancel = winui::button(
            ui,
            r(o, cancel_at.0, 455.0, cancel_at.1, 21.0),
            "Cancel",
            ButtonKind::Normal,
            false,
            None,
        )
        .clicked();
        // Escape answers the playlist's question first, when it's asked.
        let asking = self.list.as_ref().is_some_and(|l| l.asking());
        if cancel || (winui::escape_pressed(ui) && !asking) {
            return Outcome::Closed;
        }
        if ready && (now || later) {
            // A playlist of many asks first; Yes comes back as `confirmed`.
            if let Some(list) = &mut self.list
                && list.ask(now)
            {
                return Outcome::Open;
            }
            self.start_now = Some(now);
            return Outcome::Done(());
        }
        if let Some(now) = self.confirmed.take()
            && ready
        {
            self.start_now = Some(now);
            return Outcome::Done(());
        }
        Outcome::Open
    }

    fn recording_controls(&mut self, ui: &mut Ui, o: Pos2) -> bool {
        let p = ui.painter().clone();
        let field = |ui: &mut Ui, y, key, caption, value: &mut String| {
            winui::fit(
                ui,
                &p,
                o.x + 11.0,
                o.y + y + 14.0,
                caption,
                winui::TEXT(),
                o.x + 183.0,
                key,
            );
            winui::edit(ui, r(o, 189.0, y, 130.0, 21.0), value, true, false);
        };
        field(
            ui,
            313.0,
            "record-limit",
            crate::i18n::t("Time limit (optional)"),
            &mut self.recording_limit,
        );
        let playlist_controls = self.recording_has_playlist_controls();
        if playlist_controls {
            winui::checkbox_until(
                ui,
                pos2(o.x + 11.0, o.y + 342.0),
                &mut self.recording_advanced,
                "Advanced",
                true,
                Some(o.x + 489.0),
            );
        }
        let advanced = playlist_controls && self.recording_advanced;
        if advanced {
            field(
                ui,
                366.0,
                "record-refresh",
                crate::i18n::t("Playlist refresh (seconds)"),
                &mut self.recording_refresh,
            );
            field(
                ui,
                394.0,
                "record-initial",
                crate::i18n::t("Initial segments"),
                &mut self.recording_initial,
            );
        }
        let invalid = self.recording_options().is_none();
        let message = if invalid {
            crate::i18n::t(
                "Use positive times such as 30:00, and a whole number for initial segments.",
            )
        } else if advanced {
            crate::i18n::t(
                "Blank uses playlist timing and starts near live. Zero waits for new segments.",
            )
        } else {
            crate::i18n::t(
                "Leave the time limit blank to record until you stop or the stream ends.",
            )
        };
        winui::fit(
            ui,
            &p,
            o.x + 11.0,
            o.y + 439.0,
            message,
            if invalid {
                winui::ERROR()
            } else {
                winui::MUTED()
            },
            o.x + 489.0,
            "recording-help",
        );
        invalid
    }
}

impl VideoDialog {
    fn audio_row(&self, ui: &mut Ui, rect: egui::Rect, audio: &ManifestAudio) -> Option<AudioPick> {
        let mut items = vec![
            crate::i18n::mark("Automatic audio"),
            crate::i18n::mark("No audio"),
            crate::i18n::mark("All audio tracks"),
        ];
        items.extend(audio.tracks.iter().map(|track| track.label.as_str()));
        let selected = match &self.audio_pick {
            AudioPick::Automatic => 0,
            AudioPick::None => 1,
            AudioPick::All => 2,
            AudioPick::Track(id) => audio
                .tracks
                .iter()
                .position(|track| &track.id == id)
                .map_or(0, |i| i + 3),
        };
        winui::combo_light(ui, rect, &items, selected, true, "video-audio-track").map(|i| match i {
            0 => AudioPick::Automatic,
            1 => AudioPick::None,
            2 => AudioPick::All,
            i => AudioPick::Track(audio.tracks[i - 3].id.clone()),
        })
    }

    /// Subtitles (#68): a language the video has, from the uploader or the site's automatic
    /// captions, saved beside the video (`<name>.<language>.srt`) or put into it (ffmpeg).
    /// The list starts at `bx`, after the labels' column; true when it can be chosen from (its
    /// label is greyed otherwise).
    fn subtitles_row(
        &mut self,
        ui: &mut Ui,
        o: Pos2,
        bx: f32,
        ffmpeg: bool,
        cuts_timeline: bool,
    ) -> bool {
        let choice = self.chosen_quality();
        let audio = choice.as_deref().is_some_and(sdl_tools::resolve::is_audio);
        let holds = choice
            .as_deref()
            .is_some_and(sdl_tools::resolve::holds_subtitles);
        let on = !self.subs.is_empty() && !audio && !cuts_timeline;
        let items = sub_items(&self.subs, self.video.is_some());
        let shown: Vec<&str> = items.iter().map(String::as_str).collect();
        let pick = if on { self.sub_pick } else { 0 };
        if let Some(i) = winui::combo_light(
            ui,
            r(o, bx, 315.0, 200.0, 21.0),
            &shown,
            pick.min(shown.len().saturating_sub(1)),
            on,
            "video-subs",
        ) {
            self.sub_pick = i;
        }
        let chosen = on && self.sub_pick > 0;
        let mut embed = self.embed && chosen && ffmpeg && holds;
        let resp = winui::checkbox_until(
            ui,
            pos2(o.x + bx + 212.0, o.y + 319.0),
            &mut embed,
            // i18n: checkbox in Download video: subtitles go inside the video file instead of a separate .srt file beside it
            "Put them into the video",
            chosen && ffmpeg && holds,
            Some(o.x + 489.0),
        );
        let resp = winui::why_disabled(
            resp,
            chosen && !ffmpeg,
            // i18n: why "Put them into the video" is greyed: ffmpeg (a helper program) is not installed
            "This needs ffmpeg",
        );
        winui::why_disabled(
            resp,
            chosen && ffmpeg && !holds,
            // i18n: why "Put them into the video" is greyed: the chosen file type can't hold subtitles
            "Only MP4 and MKV videos can hold subtitles",
        );
        if chosen && ffmpeg && holds {
            self.embed = embed;
        }
        on
    }
}

/// "All the uploader's" is offered when they gave two languages or more.
fn all_offered(subs: &[SubChoice]) -> bool {
    subs.iter().filter(|s| !s.automatic).count() >= 2
}

/// The Subtitles list (English where it is SDL's words; combo_light shows them translated):
/// None, All the uploader's, then each language, the automatic ones marked.
fn sub_items(subs: &[SubChoice], looked_up: bool) -> Vec<String> {
    let mut out = vec![if looked_up && subs.is_empty() {
        // i18n: in the Subtitles list of Download video: the video has no subtitles
        crate::i18n::mark("None on this page").to_owned()
    } else {
        // i18n: in the Subtitles list of Download video: download no subtitles
        crate::i18n::mark("None").to_owned()
    }];
    if all_offered(subs) {
        // i18n: in the Subtitles list of Download video: every language the video's uploader gave
        out.push(crate::i18n::mark("All the uploader's").to_owned());
    }
    for s in subs {
        out.push(if s.automatic {
            crate::i18n::fmt(
                // i18n: in the Subtitles list of Download video: {language} = a language's name; the site made these subtitles automatically (speech recognition)
                crate::i18n::t("{language}, automatic"),
                &[("language", &s.name)],
            )
        } else {
            s.name.clone()
        });
    }
    out
}

/// The entry of the Subtitles list that `pref` (the last video's choice) stands for in this
/// video's: the same language (the uploader's before the automatic one, then any variant of
/// it: `pt` for `pt-BR`), every uploader's language again, or none.
fn pick_for(subs: &[SubChoice], pref: &Subs) -> usize {
    let all = all_offered(subs);
    let first = 1 + usize::from(all);
    let Some(want) = pref.langs.first() else {
        return 0;
    };
    if want == ALL_UPLOADERS {
        return if all {
            1
        } else {
            subs.iter()
                .position(|s| !s.automatic)
                .map_or(0, |i| i + first)
        };
    }
    let base = |c: &str| c.split(['-', '_']).next().unwrap_or(c).to_ascii_lowercase();
    subs.iter()
        .position(|s| s.code == *want && s.automatic == pref.automatic)
        .or_else(|| subs.iter().position(|s| s.code == *want))
        .or_else(|| subs.iter().position(|s| base(&s.code) == base(want)))
        .map_or(0, |i| i + first)
}

/// yt-dlp's view of the browser's request context.
pub fn from_browser(c: &sdl_ipc::Command) -> sdl_tools::proc::FromBrowser {
    sdl_tools::proc::FromBrowser {
        referer: c.referer.clone(),
        user_agent: c.user_agent.clone(),
        cookies: c.cookies.clone(),
        jar: c.cookie_jar.clone(),
    }
}

/// The size the server says for a plain file at `page`, asked as the browser would (its Referer,
/// its cookies, its user agent). None when it won't say: the window then says "size unknown", as
/// it always did. A cookie jar (a whole site's cookies, for yt-dlp) isn't used: the header is.
fn direct_size(
    rt: &tokio::runtime::Handle,
    page: &str,
    browser: &sdl_tools::proc::FromBrowser,
) -> Option<u64> {
    use reqwest::header::{COOKIE, HeaderMap, HeaderValue, REFERER};
    let url = url::Url::parse(page).ok()?;
    let mut headers = HeaderMap::new();
    for (name, value) in [(REFERER, &browser.referer), (COOKIE, &browser.cookies)] {
        if let Some(v) = value.as_deref().and_then(|v| HeaderValue::from_str(v).ok()) {
            headers.insert(name, v);
        }
    }
    let mut opts = crate::settings::own_net();
    if let Some(agent) = &browser.user_agent {
        opts.user_agent = agent.clone();
    }
    rt.block_on(sdl_engine::probe(url, headers, &opts))
        .ok()?
        .size
}

/// A browser's name as people know it, from yt-dlp's (`chrome`: Chrome).
pub fn browser_label(name: &str) -> &'static str {
    match name {
        "firefox" => "Firefox",
        "chrome" => "Chrome",
        "edge" => "Edge",
        "brave" => "Brave",
        "opera" => "Opera",
        "vivaldi" => "Vivaldi",
        "chromium" => "Chromium",
        "whale" => "Whale",
        "safari" => "Safari",
        _ => "?",
    }
}

/// yt-dlp's reason in plain words where it is one users meet often; otherwise its own text.
/// `sent`: the browser's extension passed the page's cookies; `store`: else, the browser whose
/// cookies yt-dlp read (Options → Sites Logins → Cookies for video sites, #229).
fn lookup_error(e: &str, sent: bool, store: Option<&sdl_tools::proc::BrowserCookies>) -> String {
    let lower = e.to_ascii_lowercase();
    let browser = store.map_or("?", |b| browser_label(&b.browser));
    let named = |text: &str| crate::i18n::fmt(crate::i18n::t(text), &[("browser", browser)]);
    // The browser's cookies yt-dlp couldn't read come first: the site's "sign in" that follows
    // is only their result.
    if store.is_some() && sdl_tools::proc::cookie_trouble(&lower) {
        return if lower.contains("could not copy chrome cookie database") {
            // i18n: the Download video window: yt-dlp couldn't read the cookies of the browser chosen in Options (Chrome, Edge...), which holds them while it runs; {browser} = its name
            named(
                "yt-dlp can't read {browser}'s cookies while {browser} is open. Close {browser} and look the page up again, or choose Firefox in Options → Sites Logins.",
            )
        } else if lower.contains("could not find") {
            // i18n: the Download video window: the browser chosen in Options has no cookies on this computer (not installed, or another profile); {browser} = its name
            named(
                "yt-dlp found no cookies of {browser} on this computer. Check the browser and its profile in Options → Sites Logins.",
            )
        } else if cfg!(windows)
            && (lower.contains("decrypt") || lower.contains("unknown cookie version"))
        {
            // i18n: the Download video window: Chrome 127 and later (and Edge, Brave) on Windows encrypt their cookies so only they can read them; {browser} = its name
            named(
                "{browser} keeps its cookies locked to itself on Windows, so yt-dlp can't read them. Choose Firefox in Options → Sites Logins, or use the Download video button over the video in {browser}.",
            )
        } else if ["keyring", "secretstorage", "kwallet", "decrypt"]
            .iter()
            .any(|k| lower.contains(k))
        {
            // i18n: the Download video window (Linux, macOS): the key to the browser's cookies is in the system's keyring (GNOME Keyring, KWallet, the macOS keychain), which didn't give it; {browser} = its name
            named(
                "yt-dlp couldn't get the key to {browser}'s cookies from the system's keyring. Unlock the keyring and look the page up again.",
            )
        } else {
            crate::i18n::fmt(
                // i18n: the Download video window: yt-dlp couldn't read the cookies of the browser chosen in Options; {browser} = its name, {error} = yt-dlp's words
                crate::i18n::t("yt-dlp couldn't read {browser}'s cookies: {error}"),
                &[("browser", browser), ("error", e)],
            )
        };
    }
    // A site's bot check turned yt-dlp away (#317).
    let plain = if lower.contains("anti-bot") {
        if store.is_some() {
            // i18n: the Download video window: the site's bot check (Cloudflare) turned yt-dlp away though it had the cookies of the browser chosen in Options; {browser} = its name
            return named(
                "The site's bot check (Cloudflare) refused yt-dlp, even with {browser}'s cookies. Use the Download video button over the video in {browser}, or try the page again later.",
            );
        }
        if sent {
            // i18n: the Download video window: the site's bot check (Cloudflare) turned yt-dlp away though the browser's extension passed the page's cookies
            "The site's bot check (Cloudflare) refused yt-dlp, even with your browser's cookies for this page. Try again later, or from another browser."
        } else {
            // i18n: the Download video window: the site's bot check (Cloudflare) turned yt-dlp away and no browser cookies were used
            "The site's bot check (Cloudflare) refused yt-dlp. If the page opens in your browser, choose that browser in Options → Sites Logins → Cookies for video sites and look the page up again, or use the Download video button over the video."
        }
    } else if lower.contains("drm") {
        // i18n: the Download video window: the page's video is copy-protected
        "This video is protected (DRM): no tool can save it."
    } else if lower.contains("unsupported url") {
        // i18n: the Download video window: yt-dlp found no video on the page
        "No video found on this page. Play the video, then use the Download video button over it."
    } else if lower.contains("sign in")
        || lower.contains("login")
        || lower.contains("private video")
    {
        if store.is_some() {
            // i18n: the Download video window: the site asked for a sign-in although yt-dlp had the cookies of the browser chosen in Options; {browser} = its name
            return named(
                "The site wants you signed in, even with {browser}'s cookies. Sign in to it in {browser}, then look the page up again.",
            );
        }
        if sent {
            // i18n: the Download video window: the site asked for a sign-in although the browser's extension passed the page's cookies
            "The site wants you signed in, even with your browser's cookies for this page. Sign in to it in your browser, then try again."
        } else {
            // i18n: the Download video window: the video needs the user to be signed in
            "This video needs you to be signed in. Use the Download video button over it in your browser, which passes your sign-in on, or choose your browser in Options → Sites Logins → Cookies for video sites."
        }
    } else {
        return e.to_owned();
    };
    crate::i18n::t(plain).to_owned()
}

/// A choice's label in the user's language: the audio choice's words translated, the rest (a
/// resolution, a type) as they are, kept left to right.
pub(crate) fn choice_label(label: &str) -> String {
    if label == sdl_tools::resolve::SUBS_ONLY_LABEL {
        return crate::i18n::t("Subtitles only").into();
    }
    if let Some(kind) = label.strip_prefix(sdl_tools::resolve::VIDEO_ONLY) {
        return crate::i18n::fmt(
            crate::i18n::t("Video only {type}"),
            &[("type", &crate::i18n::ltr(kind.trim()))],
        );
    }
    if let Some(kind) = label.strip_prefix(sdl_tools::resolve::AUDIO_ORIGINAL) {
        return crate::i18n::fmt(
            // i18n: a choice in the Download video window: only the sound, the site's own file as it is (not converted); {type} is WEBM, M4A…
            crate::i18n::t("Audio only, original {type}"),
            &[("type", &crate::i18n::ltr(kind.trim()))],
        );
    }
    match label.strip_prefix(sdl_tools::resolve::AUDIO_ONLY) {
        Some(kind) => crate::i18n::fmt(
            // i18n: a choice in the Download video window: only the sound; {type} is MP3, M4A…
            crate::i18n::t("Audio only {type}"),
            &[("type", &crate::i18n::ltr(kind.trim()))],
        ),
        None => crate::i18n::ltr(label),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_uses_advanced_values_only_when_enabled() {
        let mut dialog = VideoDialog::for_page(
            PathBuf::from("v"),
            "https://example.test/live",
            Default::default(),
        );
        dialog.recording_limit = "30:00".into();
        dialog.recording_refresh = "invalid".into();
        dialog.recording_initial = "0".into();
        assert_eq!(
            dialog.recording_options(),
            RecordingOptions::parse("30:00", "", "")
        );

        dialog.recording_advanced = true;
        assert_eq!(dialog.recording_options(), None);
        dialog.recording_refresh = "2".into();
        assert_eq!(
            dialog.recording_options(),
            RecordingOptions::parse("30:00", "2", "0")
        );

        dialog.recording_advanced = false;
        assert_eq!(
            dialog.recording_options(),
            RecordingOptions::parse("30:00", "", "")
        );
    }

    /// #359: a Dailymotion player embedded in another site is looked up at the video's own page,
    /// without that site as its Referer (Dailymotion answers 403); any other page keeps it.
    #[test]
    fn arbitrary_video_page_starts_lookup_and_preserves_the_address() {
        let page = "https://example.org/course?lesson=2#part";
        let picker = VideoDialog::for_page(PathBuf::from("v"), page, Default::default());
        assert_eq!(picker.page, page);
        assert!(picker.auto_look);
        assert!(picker.context.url.is_none());
    }

    #[test]
    fn an_embedded_player_taken_to_its_page_drops_the_embedding_sites_referer() {
        let from = |page: &str| {
            let context = sdl_ipc::Command {
                referer: Some("https://news.test/article".into()),
                ..Default::default()
            };
            VideoDialog::for_page(PathBuf::from("v"), page, context)
        };
        let embed = from("https://geo.dailymotion.com/player/x1abc.html?video=x9xyz12");
        assert_eq!(embed.page, "https://www.dailymotion.com/video/x9xyz12");
        assert_eq!(embed.context().referer, None);
        let plain = from("https://player.vimeo.test/video/1");
        assert_eq!(
            plain.context().referer.as_deref(),
            Some("https://news.test/article")
        );
    }

    /// #317: Cloudflare's check in plain words, saying what to try for each kind of cookies had.
    #[test]
    fn a_bot_check_says_what_to_try() {
        let check = "yt-dlp failed: [generic] Got HTTP Error 403 caused by Cloudflare anti-bot challenge; try again with --extractor-args \"generic:impersonate\"";
        let none = lookup_error(check, false, None);
        assert!(none.contains("bot check"), "{none}");
        assert!(none.contains("Cookies for video sites"), "{none}");
        let sent = lookup_error(check, true, None);
        assert!(sent.contains("even with your browser's cookies"), "{sent}");
        let firefox = sdl_tools::proc::BrowserCookies::new("firefox", "").unwrap();
        let chrome_had = lookup_error(check, false, Some(&firefox));
        assert!(
            chrome_had.contains("even with Firefox's cookies"),
            "{chrome_had}"
        );
        assert_eq!(
            lookup_error("yt-dlp failed: Video unavailable", false, None),
            "yt-dlp failed: Video unavailable"
        );
    }

    /// #229: yt-dlp's refusals and its trouble with a browser's cookies, in SDL's words, saying
    /// which cookies it had.
    #[test]
    fn cookie_and_sign_in_errors_in_plain_words() {
        let bot = "yt-dlp failed: [youtube] A1WG3x-Ebpk: Sign in to confirm you're not a bot. Use --cookies-from-browser or --cookies for the authentication.";
        assert!(lookup_error(bot, false, None).contains("Cookies for video sites"));
        assert!(lookup_error(bot, true, None).contains("even with your browser's cookies"));
        let firefox = sdl_tools::proc::BrowserCookies::new("firefox", "").unwrap();
        let chrome = sdl_tools::proc::BrowserCookies::new("chrome", "").unwrap();
        assert_eq!(
            lookup_error(bot, false, Some(&firefox)),
            "The site wants you signed in, even with Firefox's cookies. Sign in to it in Firefox, then look the page up again."
        );
        // Chrome's app-bound cookies: only a warning, kept on the error (proc::with_cookie_trouble).
        let v20 = format!("{bot} (unknown cookie version: \"b'v20'\")");
        let said = lookup_error(&v20, false, Some(&chrome));
        if cfg!(windows) {
            assert!(
                said.starts_with("Chrome keeps its cookies locked"),
                "{said}"
            );
        } else {
            // No app-bound encryption elsewhere: yt-dlp's own words.
            assert!(
                said.starts_with("yt-dlp couldn't read Chrome's cookies: "),
                "{said}"
            );
        }
        // Linux: the key wasn't in the keyring.
        let v11 = format!("{bot} (cannot decrypt v11 cookies: no key found)");
        let said = lookup_error(&v11, false, Some(&chrome));
        if cfg!(windows) {
            assert!(
                said.starts_with("Chrome keeps its cookies locked"),
                "{said}"
            );
        } else {
            assert!(said.contains("system's keyring"), "{said}");
        }
        assert!(
            lookup_error(
                "yt-dlp failed: failed to load cookies (Could not copy Chrome cookie database. See  https://github.com/yt-dlp/yt-dlp/issues/7271  for more info)",
                false,
                Some(&chrome)
            )
            .starts_with("yt-dlp can't read Chrome's cookies while Chrome is open")
        );
        assert!(
            lookup_error(
                "yt-dlp failed: failed to load cookies (could not find firefox cookies database in 'C:\\p')",
                false,
                Some(&firefox)
            )
            .starts_with("yt-dlp found no cookies of Firefox")
        );
        let keyring = lookup_error(
            "yt-dlp failed: Sign in (failed to read from keyring)",
            false,
            Some(&chrome),
        );
        assert!(keyring.contains("system's keyring"), "{keyring}");
        // Anything else stays yt-dlp's own words.
        assert_eq!(
            lookup_error("yt-dlp failed: Video unavailable", false, Some(&firefox)),
            "yt-dlp failed: Video unavailable"
        );
    }

    fn sub(code: &str, automatic: bool) -> SubChoice {
        SubChoice {
            code: code.into(),
            name: code.into(),
            automatic,
        }
    }

    fn want(langs: &[&str], automatic: bool) -> Subs {
        Subs {
            langs: langs.iter().map(|l| l.to_string()).collect(),
            automatic,
            embed: false,
        }
    }

    /// The Subtitles list (#68): None, All the uploader's when they gave two or more, then each
    /// language, the automatic ones marked.
    #[test]
    fn subtitles_only_desktop_and_browser() {
        let mut d = VideoDialog::new(PathBuf::from("v"));
        d.show_sample();
        d.pick("subtitles only");
        assert!(d.subtitles_only());
        assert!(!d.chosen_subs().langs.is_empty());
        d.pick("audio only");
        assert!(!d.subtitles_only());
        assert!(d.chosen_subs().langs.is_empty());
        d.context.subs_only = true;
        d.show_sample();
        assert!(d.subtitles_only());
        assert_eq!(d.video.as_ref().unwrap().1.len(), 1);
        let mut v = d.video.take().unwrap().0;
        v.subtitles.clear();
        v.automatic.clear();
        d.set_video(v);
        assert!(d.video.is_none() && d.error.is_some());
    }

    #[test]
    fn subtitle_list_entries() {
        let subs = [sub("de", false), sub("fr", false), sub("en", true)];
        assert_eq!(
            sub_items(&subs, true),
            ["None", "All the uploader's", "de", "fr", "en, automatic"]
        );
        assert_eq!(sub_items(&subs[2..], true), ["None", "en, automatic"]);
        assert_eq!(sub_items(&[], true), ["None on this page"]);
        assert_eq!(sub_items(&[], false), ["None"]);
    }

    /// The last video's choice finds its place in the next video's list: the same language
    /// (the uploader's first), a variant of it, every uploader's again, or none.
    #[test]
    fn the_last_choice_is_offered_again() {
        let subs = [sub("de", false), sub("pt-BR", false), sub("en", true)];
        assert_eq!(pick_for(&subs, &Subs::default()), 0);
        assert_eq!(pick_for(&subs, &want(&[ALL_UPLOADERS], false)), 1);
        assert_eq!(pick_for(&subs, &want(&["de"], false)), 2);
        assert_eq!(pick_for(&subs, &want(&["pt"], false)), 3, "pt for pt-BR");
        assert_eq!(
            pick_for(&subs, &want(&["en"], false)),
            4,
            "the automatic one"
        );
        assert_eq!(pick_for(&subs, &want(&["ja"], false)), 0);
        // One uploader's language only: "all" stands for it.
        let one = [sub("fr", false), sub("en", true)];
        assert_eq!(pick_for(&one, &want(&[ALL_UPLOADERS], false)), 1);
    }

    /// Each entry stands for what yt-dlp is asked.
    #[test]
    fn entries_ask_for_their_subtitles() {
        let mut d = VideoDialog::new(PathBuf::from("."));
        d.subs = vec![sub("de", false), sub("fr", false), sub("en-orig", true)];
        d.embed = true;
        let mut at = |i: usize| {
            d.sub_pick = i;
            d.chosen_subs()
        };
        assert!(at(0).langs.is_empty());
        assert_eq!(at(1).langs, [ALL_UPLOADERS]);
        assert_eq!(at(3).langs, ["fr"]);
        let auto = at(4);
        assert_eq!(auto.langs, ["en-orig"]);
        assert!(auto.automatic && auto.embed);
    }
}
