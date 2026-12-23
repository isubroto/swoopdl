//! What a page holds, by `yt-dlp -J`: the title and the formats, turned into the few choices a
//! person picks from (one per resolution, plus audio only), as IDM's video panel offers them.

use std::path::Path;
use std::time::Duration;

use serde::Deserialize;

use crate::proc::{self, ProcError};

#[derive(Clone, Debug, PartialEq)]
pub struct Video {
    pub title: String,
    pub live: bool,
    /// Seconds.
    pub duration: Option<f64>,
    pub formats: Vec<Format>,
    /// The uploader's subtitles, by name (#68).
    pub subtitles: Vec<Track>,
    /// Bilibili's original timed comments, offered separately from subtitles.
    pub danmaku: Option<reqwest::Url>,
    /// The site's automatic captions (speech recognition, and their machine translations).
    pub automatic: Vec<Track>,
    /// The language the video is spoken in, when the site says (`en`, `pt-BR`).
    pub language: Option<String>,
    /// A plain file at this address, not a page or a stream (yt-dlp's `direct`). yt-dlp says
    /// nothing of its size then: the server is asked (`needs_size`, #320).
    pub direct: bool,
}

impl Video {
    /// A plain file whose size nobody has said yet.
    pub fn needs_size(&self) -> bool {
        self.direct && self.formats.iter().all(|f| f.size.is_none())
    }

    /// The size the file's server said.
    pub fn set_size(&mut self, size: u64) {
        for f in &mut self.formats {
            f.size = Some(size);
        }
    }
}

/// One language of subtitles a page has (#68).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
    /// yt-dlp's language code, what `--sub-langs` takes (`en`, `pt-BR`, `en-orig`).
    pub code: String,
    /// The site's name for it, else the code.
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Format {
    pub id: String,
    live_protocol: Option<LiveProtocol>,
    manifest: Option<(ManifestKind, Option<String>)>,
    hls_rendition: Option<(String, Option<u32>)>,
    language: Option<String>,
    note: Option<String>,
    pub ext: String,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    pub video: bool,
    pub audio: bool,
    /// Bytes, exact or estimated.
    pub size: Option<u64>,
    /// Kbit/s, when the site says (a stream's variants differ by it alone).
    pub tbr: Option<f64>,
}

/// One line of the choice list: what to show and what to ask yt-dlp for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub label: String,
    /// yt-dlp's `-f` selector.
    pub selector: String,
    /// The container of the result (for the file name).
    pub ext: String,
    pub size: Option<u64>,
    pub manifest_audio: Option<ManifestAudio>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ManifestKind {
    Hls,
    Dash,
    Smooth,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestAudio {
    video: ChoiceVideo,
    pub tracks: Vec<ManifestTrack>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ChoiceVideo {
    id: String,
    quality: String,
    ext: String,
    size: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestTrack {
    pub id: String,
    pub label: String,
    size: Option<u64>,
}

pub(crate) const MANIFEST_AUDIO_MERGE: &str = "manifest-audio:";

impl ManifestAudio {
    /// The selected video rendition alone, with one listed track, or with every listed track.
    pub fn choice(&self, tracks: &[ManifestTrack]) -> Choice {
        let mut selector = exact("bv", &self.video.id);
        let mut size = self.video.size;
        for track in tracks {
            selector.push('+');
            selector.push_str(&exact("ba", &track.id));
            size = size.zip(track.size).and_then(|(a, b)| a.checked_add(b));
        }
        let ext = if tracks.is_empty() {
            self.video.ext.clone()
        } else {
            selector.insert_str(0, MANIFEST_AUDIO_MERGE);
            "mkv".into()
        };
        Choice {
            label: format!("{} {}", self.video.quality, ext.to_uppercase()),
            selector,
            ext,
            size,
            manifest_audio: None,
        }
    }
}

fn exact(kind: &str, id: &str) -> String {
    let quote = if id.contains('\'') { '"' } else { '\'' };
    format!("{kind}[format_id={quote}{id}{quote}]")
}

fn selectable_id(id: &str) -> bool {
    !id.is_empty()
        && !id.contains(['\\', '[', ']', '\r', '\n'])
        && !(id.contains('\'') && id.contains('"'))
}

#[derive(Deserialize)]
struct RawVideo {
    title: Option<String>,
    is_live: Option<bool>,
    live_status: Option<String>,
    extractor_key: Option<String>,
    duration: Option<f64>,
    #[serde(default)]
    formats: Vec<RawFormat>,
    #[serde(default)]
    subtitles: Option<std::collections::BTreeMap<String, Vec<RawSub>>>,
    #[serde(default)]
    automatic_captions: Option<std::collections::BTreeMap<String, Vec<RawSub>>>,
    language: Option<String>,
    #[serde(default)]
    direct: bool,
}

/// One file of a subtitle language (its formats: srt, vtt, json3…).
#[derive(Deserialize)]
struct RawSub {
    name: Option<String>,
    ext: Option<String>,
    url: Option<String>,
}

/// Not subtitles, though yt-dlp lists them with them: a live stream's chat replay, comments
/// laid over the picture.
const NOT_SUBTITLES: [&str; 2] = ["live_chat", "danmaku"];

fn bilibili_danmaku(raw: &RawVideo) -> Option<reqwest::Url> {
    if !matches!(
        raw.extractor_key.as_deref(),
        Some("BiliBili" | "BiliBiliBangumi")
    ) {
        return None;
    }
    raw.subtitles
        .as_ref()?
        .get("danmaku")?
        .iter()
        .find_map(|file| {
            if file.ext.as_deref() != Some("xml") {
                return None;
            }
            let url = reqwest::Url::parse(file.url.as_deref()?).ok()?;
            crate::pages::is_bilibili_danmaku(&url).then_some(url)
        })
}

/// A page's subtitle languages, by name (the code when the site gives none).
fn tracks(raw: Option<std::collections::BTreeMap<String, Vec<RawSub>>>) -> Vec<Track> {
    let mut out: Vec<Track> = raw
        .unwrap_or_default()
        .into_iter()
        .filter(|(code, files)| !files.is_empty() && !NOT_SUBTITLES.contains(&code.as_str()))
        .map(|(code, files)| Track {
            name: files
                .iter()
                .find_map(|f| f.name.clone())
                .map(|n| n.trim().to_owned())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| code.clone()),
            code,
        })
        .collect();
    out.sort_by_key(|t| t.name.to_lowercase());
    out
}

#[derive(Deserialize)]
struct RawFormat {
    format_id: String,
    protocol: Option<String>,
    url: Option<String>,
    manifest_url: Option<String>,
    has_drm: Option<serde_json::Value>,
    ext: Option<String>,
    height: Option<u32>,
    fps: Option<f64>,
    vcodec: Option<String>,
    acodec: Option<String>,
    filesize: Option<u64>,
    filesize_approx: Option<u64>,
    tbr: Option<f64>,
    language: Option<String>,
    format_note: Option<String>,
    format_index: Option<u32>,
}

fn manifest_format(f: &RawFormat) -> Option<(ManifestKind, Option<String>)> {
    if !matches!(
        f.has_drm,
        None | Some(serde_json::Value::Null | serde_json::Value::Bool(false))
    ) || !selectable_id(&f.format_id)
    {
        return None;
    }
    let kind = match f.protocol.as_deref()? {
        "m3u8" | "m3u8_native" => ManifestKind::Hls,
        "http_dash_segments" | "dash" => ManifestKind::Dash,
        "ism" => ManifestKind::Smooth,
        _ => return None,
    };
    Some((kind, f.manifest_url.clone()))
}

/// Whether `title` is only the last part of `page`'s address, which is what yt-dlp calls a video
/// on a site it has no page reader for (#345: on some servers that part is a long hash).
pub fn named_after_address(title: &str, page: &str) -> bool {
    let Some(last) = url::Url::parse(page).ok().and_then(|u| {
        u.path_segments()
            .and_then(|mut p| p.next_back().map(str::to_owned))
    }) else {
        return false;
    };
    let last = percent_encoding::percent_decode_str(&last).decode_utf8_lossy();
    let stem = last.rsplit_once('.').map_or(last.as_ref(), |(s, _)| s);
    !stem.is_empty() && title.trim() == stem
}

/// Parse `yt-dlp -J` output.
pub fn parse(json: &[u8]) -> Option<Video> {
    let raw: RawVideo = serde_json::from_slice(json).ok()?;
    let danmaku = bilibili_danmaku(&raw);
    let generic_single_format =
        raw.extractor_key.as_deref() == Some("Generic") && raw.formats.len() == 1;
    // yt-dlp: "none" means the stream isn't there; a missing codec is just unknown (plain
    // files on generic sites carry both).
    let has = |c: &Option<String>| c.as_deref() != Some("none");
    Some(Video {
        title: raw.title.unwrap_or_else(|| "video".into()),
        live: raw.is_live == Some(true) || raw.live_status.as_deref() == Some("is_live"),
        duration: raw.duration,
        formats: raw
            .formats
            .into_iter()
            .map(|f| Format {
                manifest: manifest_format(&f),
                hls_rendition: if matches!(f.protocol.as_deref(), Some("m3u8" | "m3u8_native")) {
                    f.url.clone().map(|url| (url, f.format_index))
                } else {
                    None
                },
                language: f.language,
                note: f.format_note,
                live_protocol: live_protocol(
                    f.protocol.as_deref(),
                    f.has_drm.as_ref(),
                    f.vcodec.as_deref(),
                    f.acodec.as_deref(),
                    generic_single_format,
                    dash_manifest_url(f.manifest_url.as_deref(), f.url.as_deref()),
                ),
                video: has(&f.vcodec),
                audio: has(&f.acodec),
                id: f.format_id,
                ext: f.ext.unwrap_or_default(),
                height: f.height,
                fps: f.fps,
                size: f.filesize.or(f.filesize_approx),
                tbr: f.tbr,
            })
            .collect(),
        subtitles: tracks(raw.subtitles),
        danmaku,
        automatic: tracks(raw.automatic_captions),
        language: raw.language,
        direct: raw.direct,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LiveHls {
    KnownTracks,
    NeedsTrackCheck,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LiveProtocol {
    Hls,
    Dash,
    Http,
}

pub(crate) fn dash_manifest_url<'a>(
    explicit: Option<&'a str>,
    media: Option<&'a str>,
) -> Option<&'a str> {
    explicit.or_else(|| {
        media.filter(|url| {
            url::Url::parse(url).is_ok_and(|url| url.path().to_ascii_lowercase().ends_with(".mpd"))
        })
    })
}

pub(crate) fn live_protocol(
    protocol: Option<&str>,
    drm: Option<&serde_json::Value>,
    video: Option<&str>,
    audio: Option<&str>,
    generic_single_format: bool,
    url: Option<&str>,
) -> Option<LiveProtocol> {
    if !matches!(
        drm,
        None | Some(serde_json::Value::Null | serde_json::Value::Bool(false))
    ) || (video == Some("none") && audio == Some("none"))
    {
        return None;
    }
    match protocol? {
        "m3u8" | "m3u8_native" => {
            live_hls_format(protocol, drm, video, audio, generic_single_format)
                .map(|_| LiveProtocol::Hls)
        }
        "http_dash_segments" | "dash"
            if url
                .and_then(|url| url::Url::parse(url).ok())
                .is_some_and(|url| matches!(url.scheme(), "http" | "https")) =>
        {
            Some(LiveProtocol::Dash)
        }
        "http" | "https" => Some(LiveProtocol::Http),
        _ => None,
    }
}

pub(crate) fn live_hls_format(
    protocol: Option<&str>,
    drm: Option<&serde_json::Value>,
    video: Option<&str>,
    audio: Option<&str>,
    generic_single_format: bool,
) -> Option<LiveHls> {
    if !matches!(protocol, Some("m3u8" | "m3u8_native"))
        || !matches!(
            drm,
            None | Some(serde_json::Value::Null | serde_json::Value::Bool(false))
        )
    {
        return None;
    }
    let known = |codec: Option<&str>| codec.is_some_and(|name| !name.is_empty());
    if video == Some("none") && audio == Some("none") {
        return None;
    }
    if known(video) && known(audio) {
        Some(LiveHls::KnownTracks)
    } else if generic_single_format {
        // A directly opened media playlist may report no codec names. Check its first segment.
        Some(LiveHls::NeedsTrackCheck)
    } else {
        None
    }
}

/// The video-only recording label starts with this (the app translates it).
pub const VIDEO_ONLY: &str = "Video only";

const FFMPEG_RECORDING: &str = "live-ffmpeg:";

pub fn recording_has_playlist_controls(selector: &str) -> bool {
    !selector.starts_with(FFMPEG_RECORDING)
}

pub(crate) fn recording_lookup_selector(selector: &str) -> &str {
    selector.strip_prefix(FFMPEG_RECORDING).unwrap_or(selector)
}

pub fn recording_choices(video: &Video) -> Vec<Choice> {
    let mut formats: Vec<_> = video
        .formats
        .iter()
        .filter(|f| f.live_protocol.is_some())
        .collect();
    let multiple = formats.len() > 1;
    formats.sort_by(|a, b| {
        (b.video && b.audio)
            .cmp(&(a.video && a.audio))
            .then_with(|| b.video.cmp(&a.video))
            .then_with(|| b.height.cmp(&a.height))
            .then_with(|| {
                b.tbr
                    .unwrap_or_default()
                    .total_cmp(&a.tbr.unwrap_or_default())
            })
    });
    let pairable = |f: &Format| {
        !f.id.is_empty()
            && f.id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    let mut combined = Vec::new();
    let mut single = Vec::new();
    for f in &formats {
        let label = match (f.height, f.tbr) {
            (Some(h), Some(rate)) => format!("{h}p MKV ({rate:.0} kbps)"),
            (Some(h), None) => format!("{h}p MKV"),
            (None, Some(rate)) => format!("MKV ({rate:.0} kbps)"),
            _ if multiple => format!("MKV ({})", f.id),
            _ => "MKV".into(),
        };
        if f.video
            && !f.audio
            && pairable(f)
            && let Some(audio) = formats.iter().find(|audio| {
                audio.audio
                    && !audio.video
                    && audio.live_protocol == f.live_protocol
                    && pairable(audio)
            })
        {
            combined.push(Choice {
                label: label.clone(),
                selector: format!("{FFMPEG_RECORDING}{}+{}", f.id, audio.id),
                ext: "mkv".into(),
                size: None,
                manifest_audio: None,
            });
        }
        let choice = Choice {
            label: match (f.video, f.audio) {
                (true, false) => format!("{VIDEO_ONLY} {label}"),
                (false, true) => format!("{AUDIO_ONLY} {label}"),
                _ => label,
            },
            selector: if f.live_protocol == Some(LiveProtocol::Hls) {
                f.id.clone()
            } else {
                format!("{FFMPEG_RECORDING}{}", f.id)
            },
            ext: "mkv".into(),
            size: None,
            manifest_audio: None,
        };
        if f.video && f.audio {
            combined.push(choice);
        } else {
            single.push(choice);
        }
    }
    combined.extend(single);
    combined
}

/// A subtitle language offered in the video window (#68).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubChoice {
    pub code: String,
    pub name: String,
    /// The site's automatic captions, not the uploader's.
    pub automatic: bool,
}

/// The subtitle languages to offer, the uploader's first (all of them), then the automatic
/// captions that are worth a place: the ones in the language spoken (YouTube marks them
/// `-orig`), and their translations into `wanted` (the interface language) and English. A
/// site's automatic list holds a translation into every language it knows, a hundred and more:
/// offered whole, the list would be useless.
pub fn sub_choices(v: &Video, wanted: &str) -> Vec<SubChoice> {
    let mut out: Vec<SubChoice> = v
        .subtitles
        .iter()
        .map(|t| SubChoice {
            code: t.code.clone(),
            name: t.name.clone(),
            automatic: false,
        })
        .collect();
    // `pt-BR` and `pt` are the same language here.
    let base = |c: &str| c.split(['-', '_']).next().unwrap_or(c).to_ascii_lowercase();
    let spoken = v.language.as_deref().map(base);
    let worth = |t: &Track| {
        t.code.ends_with("-orig")
            || spoken.as_deref() == Some(base(&t.code).as_str())
            || base(&t.code) == base(wanted)
            || base(&t.code) == "en"
    };
    for t in v.automatic.iter().filter(|t| worth(t)) {
        // The uploader's own in that language is the better one.
        if v.subtitles.iter().any(|u| u.code == t.code) {
            continue;
        }
        out.push(SubChoice {
            code: t.code.clone(),
            name: t.name.clone(),
            automatic: true,
        });
    }
    if out.is_empty()
        && let Some(t) = v.automatic.first()
    {
        out.push(SubChoice {
            code: t.code.clone(),
            name: t.name.clone(),
            automatic: true,
        });
    }
    out
}

// Swoopdl, modified 2026-12-23. Subtitle-only downloads adapted from MDM (GPL-3.0-or-later).
/// The subtitles "Subtitles only" saves when none are chosen yet (#2731), of those offered
/// (`subs`, in [`sub_choices`]' order): the interface's language `wanted` when the video has it
/// (the uploader's own before the automatic captions; the exact code before a variant of it,
/// `pt-PT` for `pt`), else the video's own language (`spoken`, yt-dlp's `language`), else the
/// first one listed. None when none are offered. The Download video window and the browser's
/// video button both pick with it.
pub fn subs_only_pick<'a>(
    subs: &'a [SubChoice],
    wanted: &str,
    spoken: Option<&str>,
) -> Option<&'a SubChoice> {
    let base = |c: &str| c.split(['-', '_']).next().unwrap_or(c).to_ascii_lowercase();
    let find = |lang: &str| {
        let exact = |automatic: bool| {
            subs.iter()
                .find(|s| s.automatic == automatic && s.code.eq_ignore_ascii_case(lang))
        };
        let near = |automatic: bool| {
            subs.iter()
                .find(|s| s.automatic == automatic && base(&s.code) == base(lang))
        };
        exact(false)
            .or_else(|| near(false))
            .or_else(|| exact(true))
            .or_else(|| near(true))
    };
    let named = |lang: &&str| !lang.trim().is_empty();
    Some(wanted)
        .filter(named)
        .and_then(find)
        .or_else(|| spoken.filter(named).and_then(find))
        .or_else(|| subs.first())
}
/// The selector of Download video's "Subtitles only" choice (#2542): the subtitles chosen are
/// saved as files (`<name>.<language>.srt`, as beside a video), and no video or sound is
/// downloaded.
pub const SUBS_ONLY: &str = "subs:";
/// That choice's label (the app translates it).
pub const SUBS_ONLY_LABEL: &str = "Subtitles only";

/// A selector that saves only the subtitles ([`SUBS_ONLY`]).
pub fn subtitles_only(selector: &str) -> bool {
    selector == SUBS_ONLY
}

pub fn with_subtitles_only(mut choices: Vec<Choice>, v: &Video) -> Vec<Choice> {
    if !v.subtitles.is_empty() || !v.automatic.is_empty() {
        choices.push(Choice {
            label: SUBS_ONLY_LABEL.into(),
            selector: SUBS_ONLY.into(),
            ext: "srt".into(),
            size: None,
            manifest_audio: None,
        });
    }
    choices
}

/// A page that lists videos (#69): a playlist, a channel, an album; what one look-up says of
/// it. Its videos are listed afterwards, streamed (`crate::playlist`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListPage {
    pub title: String,
    /// How many videos, when the site says (a playlist does, a channel doesn't).
    pub total: Option<u64>,
}

/// What a page is: one video, or a list of them.
#[derive(Clone, Debug, PartialEq)]
pub enum Looked {
    Video(Video),
    List(ListPage),
}

#[derive(Deserialize)]
struct RawKind {
    #[serde(rename = "_type")]
    kind: Option<String>,
    title: Option<String>,
    playlist_count: Option<u64>,
}

/// Parse `yt-dlp -J` output: a video, or a list's first page (`_type: playlist`).
pub fn parse_looked(json: &[u8]) -> Option<Looked> {
    let kind: RawKind = serde_json::from_slice(json).ok()?;
    if kind.kind.as_deref() == Some("playlist") {
        return Some(Looked::List(ListPage {
            title: kind
                .title
                .map(|t| t.trim().to_owned())
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "playlist".into()),
            total: kind.playlist_count,
        }));
    }
    parse(json).map(Looked::Video)
}

/// Look `url` up with yt-dlp: one video (`--no-playlist`: a video in a playlist is that video),
/// or, for a page that is a list, only what it is and its first entry, flat (#69: never every
/// video of a 6,000-long playlist at once; `--flat-playlist -I 1:1` doesn't change a video's
/// look-up).
pub fn look_up(exe: &Path, url: &str, browser: &proc::FromBrowser) -> Result<Looked, ProcError> {
    let mut args: Vec<String> = [
        "-J",
        "--no-playlist",
        "--flat-playlist",
        "--playlist-items",
        "1:1",
        "--no-warnings",
    ]
    .map(String::from)
    .to_vec();
    // Kept until yt-dlp has answered.
    let (theirs, _cookies) = browser.args(url)?;
    args.extend(theirs);
    let out = proc::look_up(exe, &args, url, Duration::from_secs(90))?;
    parse_looked(&out.json).ok_or_else(|| ProcError::Failed {
        tool: "yt-dlp".into(),
        message: "it gave no video information".into(),
    })
}

/// Look `url` up as one video (a list is an error here).
pub fn resolve(exe: &Path, url: &str, browser: &proc::FromBrowser) -> Result<Video, ProcError> {
    match look_up(exe, url, browser)? {
        Looked::Video(v) => Ok(v),
        Looked::List(l) => Err(ProcError::Failed {
            tool: "yt-dlp".into(),
            message: format!("the address is a list of videos ({})", l.title),
        }),
    }
}

/// The audio choice's label starts with this (the app translates it).
pub const AUDIO_ONLY: &str = "Audio only";
/// The sound as the site has it, not converted (#70): its label starts with this.
pub const AUDIO_ORIGINAL: &str = "Audio only original";

/// Opus and FLAC choices' selectors (#70): the best sound converted by ffmpeg (Opus as is when
/// it already is Opus: yt-dlp then only moves it into an `.opus` file).
pub const OPUS: &str = "opus:";
pub const FLAC: &str = "flac:";

/// What an audio choice converts to: the file type and yt-dlp's `--audio-quality`, if any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioOut {
    pub format: &'static str,
    pub quality: Option<String>,
}

/// The conversion an audio choice's selector asks for (MP3 #32, Opus and FLAC #70); none for a
/// video or the original sound.
pub fn audio_conversion(selector: &str) -> Option<AudioOut> {
    if let Some(q) = mp3_quality(selector) {
        return Some(AudioOut {
            format: "mp3",
            quality: Some(q),
        });
    }
    match selector {
        OPUS => Some(AudioOut {
            format: "opus",
            quality: None,
        }),
        FLAC => Some(AudioOut {
            format: "flac",
            quality: None,
        }),
        _ => None,
    }
}

/// An MP3 choice's selector: `mp3:<kbps>`, the best sound converted to MP3 by ffmpeg at that
/// constant bitrate, or `mp3:0` at its best variable one (`VideoJob::start`; #32).
pub const MP3: &str = "mp3:";

/// The MP3 bitrates offered, best first.
pub const MP3_RATES: [u32; 4] = [320, 256, 192, 128];

/// yt-dlp's `--audio-quality` for an MP3 choice's `<kbps>` (`MP3`): `0` (the best variable
/// bitrate) or a bitrate SDL offers, written exactly (`192`, not `+192` or `0192`); none for
/// anything else.
pub fn mp3_quality(selector: &str) -> Option<String> {
    let kbps = selector.strip_prefix(MP3)?;
    if kbps == "0" {
        return Some("0".into());
    }
    MP3_RATES
        .iter()
        .find(|k| k.to_string() == kbps)
        .map(|k| format!("{k}K"))
}

/// Containers that only ever hold sound.
fn audio_container(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "m4a" | "mp3" | "opus" | "aac" | "flac" | "wav" | "weba" | "oga" | "mka" | "isma"
    )
}

/// A choice that saves only the sound (no picture to show subtitles on, #68).
pub fn is_audio(c: &Choice) -> bool {
    c.selector == "ba" || audio_conversion(&c.selector).is_some() || audio_container(&c.ext)
}

/// A choice whose file can hold subtitles put into it (yt-dlp's `--embed-subs` with SRT).
pub fn holds_subtitles(c: &Choice) -> bool {
    matches!(
        c.ext.to_ascii_lowercase().as_str(),
        "mp4" | "mkv" | "mov" | "m4v"
    )
}

/// A video container supported by FFmpeg's chapter metadata writer.
pub fn holds_chapters(c: &Choice) -> bool {
    !is_audio(c) && (holds_subtitles(c) || c.ext.eq_ignore_ascii_case("webm"))
}

/// Would merging (ffmpeg) bring a better video than the ones already carrying their sound (#351)?
/// YouTube's only such format is 360p, and without a JavaScript runtime yt-dlp often has none:
/// the list then holds the sound alone, so the window must say why.
pub fn needs_merging(v: &Video) -> bool {
    let best = |merging: bool| {
        v.formats
            .iter()
            .filter(|f| f.video && (merging || f.audio))
            .filter_map(|f| f.height)
            .max()
    };
    best(true) > best(false)
}

fn manifest_audio(v: &Video, height: u32) -> Option<ManifestAudio> {
    // yt-dlp lists formats from worst to best. Prefer its best split video at this height.
    let video = v.formats.iter().rfind(|f| {
        f.video && !f.audio && f.height == Some(height) && f.manifest.is_some() && !f.ext.is_empty()
    })?;
    let (kind, _) = video.manifest.as_ref()?;
    let mut seen = std::collections::HashSet::new();
    let mut playlists = std::collections::HashSet::new();
    let mut renditions: Vec<_> = v
        .formats
        .iter()
        .rev()
        .filter(|f| f.audio && !f.video && f.manifest == video.manifest)
        .collect();
    if *kind == ManifestKind::Hls {
        // HLS can list the same playlist as named media and as a bare stream variant.
        renditions.sort_by_key(|f| (f.language.is_none(), f.note.is_none()));
    }
    let mut tracks: Vec<_> = renditions
        .into_iter()
        .filter_map(|f| {
            if let Some(playlist) = &f.hls_rendition
                && !playlists.insert(playlist)
            {
                return None;
            }
            let name = match kind {
                // Smooth Streaming appends the bitrate to each representation of a stream.
                ManifestKind::Smooth => f.id.rsplit_once('-').map(|(name, _)| name),
                _ => f.note.as_deref(),
            }
            .filter(|name| !matches!(*name, "" | "DASH audio"));
            let language = f
                .language
                .as_deref()
                .filter(|lang| !matches!(*lang, "" | "und"));
            let identity = if *kind == ManifestKind::Smooth {
                (name.unwrap_or(&f.id), language)
            } else {
                (f.id.as_str(), language)
            };
            if !seen.insert(identity) {
                return None;
            }
            let label = match (name, language) {
                (Some(name), Some(lang)) if !name.eq_ignore_ascii_case(lang) => {
                    format!("{name} ({lang})")
                }
                (Some(name), _) | (_, Some(name)) => name.to_owned(),
                _ => f.id.clone(),
            };
            Some(ManifestTrack {
                id: f.id.clone(),
                label,
                size: f.size,
            })
        })
        .collect();
    if tracks.is_empty() {
        return None;
    }
    let mut counts = std::collections::HashMap::new();
    for track in &tracks {
        *counts.entry(track.label.clone()).or_insert(0) += 1;
    }
    for track in &mut tracks {
        if counts[&track.label] > 1 {
            track.label = format!("{} ({})", track.label, track.id);
        }
    }
    let mut quality = format!("{height}p");
    if let Some(fps) = video.fps.filter(|fps| *fps > 31.0) {
        quality.push_str(&format!(" {}fps", fps.round()));
    }
    Some(ManifestAudio {
        video: ChoiceVideo {
            id: video.id.clone(),
            quality,
            ext: video.ext.clone(),
            size: video.size,
        },
        tracks,
    })
}

/// The choices, best first: each resolution (merged with the best audio when ffmpeg is there,
/// else only formats that carry both), then audio only.
pub fn choices(v: &Video, can_merge: bool) -> Vec<Choice> {
    let has_audio = v.formats.iter().any(|f| f.audio);
    let mut heights: Vec<u32> = v
        .formats
        .iter()
        .filter(|f| f.video && (can_merge || f.audio))
        .filter_map(|f| f.height)
        .collect();
    heights.sort_unstable_by(|a, b| b.cmp(a));
    heights.dedup();
    let best_audio = v
        .formats
        .iter()
        .filter(|f| f.audio && !f.video)
        .max_by_key(|f| f.size.unwrap_or(0));
    let mut out: Vec<Choice> = heights
        .into_iter()
        .map(|h| {
            // The largest format of that height stands for its size.
            let best = v
                .formats
                .iter()
                .filter(|f| f.video && f.height == Some(h) && (can_merge || f.audio))
                .max_by_key(|f| f.size.unwrap_or(0));
            let fps = best
                .and_then(|f| f.fps)
                .filter(|fps| *fps > 31.0)
                .map(|fps| format!(" {}fps", fps.round()))
                .unwrap_or_default();
            let (selector, ext, size) =
                if can_merge && !has_audio && best.is_some_and(|f| f.ext == "ismv") {
                    (
                        format!("bv[height={h}][ext=ismv]"),
                        "ismv".to_owned(),
                        best.and_then(|f| f.size),
                    )
                } else if can_merge {
                    let audio = best.filter(|f| !f.audio).and(best_audio);
                    (
                        format!("bv*[height={h}]+ba/b[height={h}]"),
                        "mp4".to_owned(),
                        best.and_then(|f| f.size)
                            .map(|s| s + audio.and_then(|a| a.size).unwrap_or(0)),
                    )
                } else {
                    (
                        format!("b[height={h}]"),
                        best.map(|f| f.ext.clone()).unwrap_or_else(|| "mp4".into()),
                        best.and_then(|f| f.size),
                    )
                };
            Choice {
                label: format!("{}p{fps} {}", h, ext.to_uppercase()),
                selector,
                ext,
                size,
                manifest_audio: (can_merge && !v.live)
                    .then(|| manifest_audio(v, h))
                    .flatten(),
            }
        })
        .collect();
    // Files whose resolution isn't known (generic sites, a stream's variants with a bitrate
    // only): offered by type, and by bitrate when there are several, best first. Audio
    // containers, and streams with no video codec named, aren't videos.
    let mut plain: Vec<&Format> = v
        .formats
        .iter()
        .filter(|f| f.video && f.audio && f.height.is_none() && !audio_container(&f.ext))
        .collect();
    plain.sort_by(|a, b| b.tbr.unwrap_or(0.0).total_cmp(&a.tbr.unwrap_or(0.0)));
    let several = plain.len() > 1;
    let mut labels = std::collections::HashSet::new();
    for f in plain {
        let label = match f.tbr.filter(|_| several) {
            Some(kbps) => format!("{} {} kbps", f.ext.to_uppercase(), kbps.round()),
            None => f.ext.to_uppercase(),
        };
        // Twins (the same type and rate under two IDs) once.
        if !labels.insert(label.clone()) {
            continue;
        }
        out.push(Choice {
            label,
            selector: f.id.clone(),
            ext: f.ext.clone(),
            size: f.size,
            manifest_audio: None,
        });
    }
    if let Some(a) = best_audio {
        out.push(Choice {
            // The app shows it in its language (videodlg::choice_label): the site's own file,
            // not converted (#70).
            label: format!("{AUDIO_ORIGINAL} {}", a.ext.to_uppercase()),
            selector: "ba".into(),
            ext: a.ext.clone(),
            size: a.size,
            manifest_audio: None,
        });
    }
    // MP3, converted by ffmpeg from the best sound (#32): its best variable bitrate, then each
    // constant one. Sizes from the duration (a variable one's is about 245 kbit/s).
    if can_merge && has_audio {
        let size = |kbps: u32| v.duration.map(|s| (s * f64::from(kbps) * 125.0) as u64);
        out.push(Choice {
            label: format!("{AUDIO_ONLY} MP3 VBR"),
            selector: format!("{MP3}0"),
            ext: "mp3".into(),
            size: size(245),
            manifest_audio: None,
        });
        for kbps in MP3_RATES {
            out.push(Choice {
                label: format!("{AUDIO_ONLY} MP3 {kbps} kbps"),
                selector: format!("{MP3}{kbps}"),
                ext: "mp3".into(),
                size: size(kbps),
                manifest_audio: None,
            });
        }
        // Opus (#70): about the size of the best sound when that is Opus already (it is only
        // moved into an .opus file), else of a 160 kbit/s encoding.
        let opus_size = best_audio
            .filter(|a| a.ext.eq_ignore_ascii_case("webm") || a.ext.eq_ignore_ascii_case("opus"))
            .and_then(|a| a.size)
            .or_else(|| size(160));
        out.push(Choice {
            label: format!("{AUDIO_ONLY} OPUS"),
            selector: OPUS.into(),
            ext: "opus".into(),
            size: opus_size,
            manifest_audio: None,
        });
        // FLAC (#70): lossless from a lossy source, about 900 kbit/s for 48 kHz stereo.
        out.push(Choice {
            label: format!("{AUDIO_ONLY} FLAC"),
            selector: FLAC.into(),
            ext: "flac".into(),
            size: size(900),
            manifest_audio: None,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn subtitles_only_picks_a_language_at_once() {
        let json = r#"{"title": "T", "language": "en", "formats": [],
            "subtitles": {"fr": [{"name": "French"}], "pt-BR": [{"name": "Portuguese"}]},
            "automatic_captions": {"en-orig": [{"name": "English (Original)"}],
                "en": [{"name": "English"}], "fr": [{"name": "French"}],
                "de": [{"name": "German"}]}}"#;
        let v = parse(json.as_bytes()).unwrap();
        let picked = |wanted: &str, spoken: Option<&str>| {
            let subs = sub_choices(&v, wanted);
            subs_only_pick(&subs, wanted, spoken).map(|s| (s.code.clone(), s.automatic))
        };
        let lang = |c: &str, a: bool| Some((c.to_owned(), a));
        assert_eq!(
            picked("fr", Some("en")),
            lang("fr", false),
            "the uploader's first"
        );
        assert_eq!(
            picked("pt", Some("en")),
            lang("pt-BR", false),
            "a variant of it"
        );
        assert_eq!(
            picked("de", Some("en")),
            lang("de", true),
            "else the automatic one"
        );
        assert_eq!(
            picked("en", Some("en")),
            lang("en", true),
            "the exact code first"
        );
        assert_eq!(
            picked("ja", Some("en")),
            lang("en", true),
            "else the video's own"
        );
        assert_eq!(
            picked("ja", None),
            lang("fr", false),
            "else the first listed"
        );
        assert_eq!(picked("", Some("")), lang("fr", false), "nothing named");
        assert_eq!(subs_only_pick(&[], "en", Some("en")), None, "none offered");
    }

    #[test]
    fn a_title_that_is_only_the_address() {
        let hash = "SFp1NUcrZFRkRUVrUWlqM3paMitkakJIUW9JSFhOeEZkd0ZMNEc5UHpnZm5hRkY4Vis5MjlJU00xdDVqTk1vaw";
        let page = format!("https://cdn.example/v/{hash}.mp4?sig=1");
        assert!(named_after_address(hash, &page));
        assert!(!named_after_address("A real title", &page));
        assert!(!named_after_address("watch", "not an address"));
        assert!(named_after_address(
            "my clip",
            "https://x.example/my%20clip.mp4"
        ));
    }

    use super::*;

    #[test]
    fn manifest_audio_uses_one_representation_per_smooth_track_and_excludes_other_sources() {
        let video = parse(br#"{"formats":[
            {"format_id":"video-1000","protocol":"ism","ext":"ismv","manifest_url":"https://media.test/a.ism/Manifest","vcodec":"H264","acodec":"none","height":720,"filesize":1000},
            {"format_id":"English-64","protocol":"ism","manifest_url":"https://media.test/a.ism/Manifest","vcodec":"none","acodec":"AAC","language":"eng","filesize":64},
            {"format_id":"French-128","protocol":"ism","manifest_url":"https://media.test/a.ism/Manifest","vcodec":"none","acodec":"AAC","language":"fra","filesize":128},
            {"format_id":"English-192","protocol":"ism","manifest_url":"https://media.test/a.ism/Manifest","vcodec":"none","acodec":"AAC","language":"eng","filesize":192},
            {"format_id":"protected-192","protocol":"ism","manifest_url":"https://media.test/a.ism/Manifest","vcodec":"none","acodec":"AAC","has_drm":true},
            {"format_id":"unrelated-192","protocol":"ism","manifest_url":"https://media.test/b.ism/Manifest","vcodec":"none","acodec":"AAC"}
        ]}"#).unwrap();
        assert!(
            choices(&video, false)
                .iter()
                .all(|quality| quality.manifest_audio.is_none())
        );
        let choices = choices(&video, true);
        let audio = choices[0].manifest_audio.as_ref().unwrap();
        assert_eq!(
            audio
                .tracks
                .iter()
                .map(|track| track.id.as_str())
                .collect::<Vec<_>>(),
            ["English-192", "French-128"]
        );
        let silent = audio.choice(&[]);
        assert_eq!(silent.selector, "bv[format_id='video-1000']");
        assert_eq!(silent.ext, "ismv");
        assert_eq!(silent.size, Some(1000));
        let merged = audio.choice(&audio.tracks);
        assert_eq!(
            merged.selector,
            "manifest-audio:bv[format_id='video-1000']+ba[format_id='English-192']+ba[format_id='French-128']"
        );
        assert_eq!(merged.ext, "mkv");
        assert_eq!(merged.size, Some(1320));
    }

    #[test]
    fn recording_choices_include_single_track_hls_and_prioritize_combined() {
        let video = parse(br#"{
            "is_live": true,
            "formats": [
                {"format_id":"silent", "protocol":"m3u8", "vcodec":"avc1", "acodec":"none", "height":1080},
                {"format_id":"sound", "protocol":"m3u8_native", "vcodec":"none", "acodec":"aac", "tbr":128},
                {"format_id":"combined", "protocol":"m3u8", "vcodec":"avc1", "acodec":"aac", "height":720},
                {"format_id":"dash", "protocol":"http_dash_segments", "vcodec":"none", "acodec":"aac"},
                {"format_id":"dash-audio", "protocol":"http_dash_segments", "manifest_url":"https://example.com/test.mpd", "vcodec":"none", "acodec":"aac"},
                {"format_id":"drm", "protocol":"m3u8", "vcodec":"none", "acodec":"aac", "has_drm":true},
                {"format_id":"empty", "protocol":"m3u8", "vcodec":"none", "acodec":"none"}
            ]
        }"#).unwrap();
        let choices = recording_choices(&video);
        let labels: Vec<_> = choices
            .iter()
            .map(|choice| (choice.selector.as_str(), choice.label.as_str()))
            .collect();
        assert_eq!(
            labels,
            [
                ("combined", "720p MKV"),
                ("live-ffmpeg:silent+sound", "1080p MKV"),
                ("silent", "Video only 1080p MKV"),
                ("sound", "Audio only MKV (128 kbps)"),
                ("live-ffmpeg:dash-audio", "Audio only MKV (dash-audio)"),
            ]
        );
    }

    #[test]
    fn a_streams_variants_by_bitrate() {
        let fmt = |id: &str, tbr: f64| Format {
            manifest: None,
            hls_rendition: None,
            language: None,
            note: None,
            live_protocol: None,
            id: id.into(),
            ext: "mp4".into(),
            height: None,
            fps: None,
            video: true,
            audio: true,
            size: None,
            tbr: Some(tbr),
        };
        let v = Video {
            live: false,
            title: "t".into(),
            duration: None,
            formats: vec![
                fmt("hls-640", 640.0),
                fmt("hls-1280", 1280.0),
                fmt("hls-1280b", 1280.0),
            ],
            subtitles: Vec::new(),
            danmaku: None,
            automatic: Vec::new(),
            language: None,
            direct: false,
        };
        let labels: Vec<String> = choices(&v, true)
            .into_iter()
            .map(|c| c.label)
            .filter(|l| !l.starts_with("Audio only"))
            .collect();
        assert_eq!(
            labels,
            ["MP4 1280 kbps", "MP4 640 kbps"],
            "best first, twins once"
        );
    }

    const SAMPLE: &str = r#"{
        "title": "A talk", "duration": 61.5,
        "formats": [
            {"format_id": "140", "ext": "m4a", "vcodec": "none", "acodec": "mp4a", "filesize": 1000000},
            {"format_id": "18", "ext": "mp4", "height": 360, "vcodec": "avc1", "acodec": "mp4a", "filesize": 5000000},
            {"format_id": "136", "ext": "mp4", "height": 720, "fps": 30, "vcodec": "avc1", "acodec": "none", "filesize": 20000000},
            {"format_id": "299", "ext": "mp4", "height": 1080, "fps": 60, "vcodec": "avc1", "acodec": "none", "filesize_approx": 60000000}
        ]}"#;

    #[test]
    fn choices_with_and_without_merging() {
        let v = parse(SAMPLE.as_bytes()).unwrap();
        assert_eq!(v.title, "A talk");
        let merged = choices(&v, true);
        let labels: Vec<&str> = merged.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "1080p 60fps MP4",
                "720p MP4",
                "360p MP4",
                "Audio only original M4A",
                "Audio only MP3 VBR",
                "Audio only MP3 320 kbps",
                "Audio only MP3 256 kbps",
                "Audio only MP3 192 kbps",
                "Audio only MP3 128 kbps",
                "Audio only OPUS",
                "Audio only FLAC",
            ]
        );
        // Opus from M4A is encoded (160 kbit/s); FLAC about 900 kbit/s (61.5 s).
        let opus = &merged[merged.len() - 2];
        assert_eq!((opus.selector.as_str(), opus.size), (OPUS, Some(1_230_000)));
        let flac = &merged[merged.len() - 1];
        assert_eq!((flac.selector.as_str(), flac.size), (FLAC, Some(6_918_750)));
        assert_eq!(merged[0].size, Some(61_000_000), "video + best audio");
        // MP3 (#32): converted from the best sound, sized from the duration (61.5 s).
        let mp3 = &merged[5];
        assert_eq!(
            (mp3.selector.as_str(), mp3.ext.as_str()),
            ("mp3:320", "mp3")
        );
        assert_eq!(mp3.size, Some(2_460_000));
        // Without ffmpeg only the format that has both survives, and no MP3 (it converts).
        let plain = choices(&v, false);
        let labels: Vec<&str> = plain.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, ["360p MP4", "Audio only original M4A"]);
        assert_eq!(plain[0].selector, "b[height=360]");
    }

    /// Live (#352): `SDL_LIVE_YTDLP=<yt-dlp> SDL_LIVE_PAGE=<video page> cargo test -p sdl-tools
    /// live_look_up -- --ignored --nocapture`. A look-up given cookies; with a yt-dlp that fails
    /// the way a signed-in session does (a wrapper forcing `web_embedded,tv_samsung,web` when it
    /// sees `--cookies`), the second look-up, without them, lists the page's videos.
    #[test]
    #[ignore]
    fn live_look_up_with_cookies() {
        let exe =
            std::path::PathBuf::from(std::env::var("SDL_LIVE_YTDLP").expect("SDL_LIVE_YTDLP"));
        let page = std::env::var("SDL_LIVE_PAGE").expect("SDL_LIVE_PAGE");
        let browser = proc::FromBrowser {
            cookies: Some("YSC=test".into()),
            ..Default::default()
        };
        let (mut args, _file) = browser.args(&page).unwrap();
        args.insert(0, "-J".to_owned());
        args.push("--no-playlist".to_owned());
        let out = proc::look_up(&exe, &args, &page, Duration::from_secs(120)).unwrap();
        let v = parse(&out.json).unwrap();
        let heights: std::collections::BTreeSet<u32> = v
            .formats
            .iter()
            .filter(|f| f.video)
            .filter_map(|f| f.height)
            .collect();
        println!(
            "without_cookies: {}, {} formats, video heights {heights:?}",
            out.without_cookies,
            v.formats.len()
        );
        assert!(!heights.is_empty(), "no video in {:?}", v.title);
    }

    /// #320: yt-dlp's answer for a plain file (real output, 2026.10.26) says `direct` and no size.
    #[test]
    fn a_direct_file_takes_the_size_the_server_said() {
        let json = r#"{"title": "clip", "direct": true, "ext": "mp4", "formats": [
            {"format_id": "mp4", "ext": "mp4", "vcodec": null, "acodec": null}]}"#;
        let mut v = parse(json.as_bytes()).unwrap();
        assert!(v.needs_size());
        assert_eq!(choices(&v, true)[0].size, None);
        v.set_size(430_019_588);
        assert!(!v.needs_size());
        assert_eq!(choices(&v, true)[0].size, Some(430_019_588));
        // A page's video: no such look (its sizes are the site's to say, or estimated).
        let page = r#"{"title": "t", "formats": [{"format_id": "18", "ext": "mp4"}]}"#;
        assert!(!parse(page.as_bytes()).unwrap().needs_size());
        // A file whose size yt-dlp said keeps it.
        let sized =
            r#"{"title": "t", "direct": true, "formats": [{"format_id": "mp4", "filesize": 9}]}"#;
        assert!(!parse(sized.as_bytes()).unwrap().needs_size());
    }

    /// #351: what yt-dlp lists on YouTube with no JavaScript runtime (real output, 2026.10.26):
    /// video-only streams and sound, nothing carrying both. Without ffmpeg only the sound is
    /// offered, and the window has to say that ffmpeg brings the qualities.
    #[test]
    fn only_the_sound_without_ffmpeg_and_a_muxed_format() {
        let json = r#"{"title": "T", "formats": [
            {"format_id": "sb0", "ext": "mhtml", "vcodec": "none", "acodec": "none"},
            {"format_id": "140-0", "ext": "m4a", "vcodec": "none", "acodec": "mp4a.40.2", "filesize": 900},
            {"format_id": "312", "ext": "mp4", "height": 1080, "vcodec": "avc1.64002A", "acodec": "none", "filesize": 9000},
            {"format_id": "230", "ext": "mp4", "height": 360, "vcodec": "avc1.4D401E", "acodec": "none", "filesize": 1000}]}"#;
        let v = parse(json.as_bytes()).unwrap();
        let without: Vec<String> = choices(&v, false).into_iter().map(|c| c.label).collect();
        assert_eq!(without, ["Audio only original M4A"]);
        assert!(needs_merging(&v));
        let with: Vec<String> = choices(&v, true).into_iter().map(|c| c.label).collect();
        assert_eq!(&with[..2], ["1080p MP4", "360p MP4"]);
        // A format carrying both, as good as any video: nothing more to get from merging.
        let muxed = r#"{"title": "T", "formats": [
            {"format_id": "18", "ext": "mp4", "height": 360, "vcodec": "avc1", "acodec": "mp4a"},
            {"format_id": "230", "ext": "mp4", "height": 360, "vcodec": "avc1", "acodec": "none"}]}"#;
        assert!(!needs_merging(&parse(muxed.as_bytes()).unwrap()));
        // Sound alone: nothing to merge.
        let sound = r#"{"title": "T", "formats": [
            {"format_id": "140", "ext": "m4a", "vcodec": "none", "acodec": "mp4a"}]}"#;
        assert!(!needs_merging(&parse(sound.as_bytes()).unwrap()));
    }

    /// #70: what each audio choice converts to; the original and videos convert nothing.
    #[test]
    fn audio_conversions() {
        let c = |s: &str| audio_conversion(s).map(|a| (a.format, a.quality));
        assert_eq!(c("mp3:320"), Some(("mp3", Some("320K".into()))));
        assert_eq!(c(OPUS), Some(("opus", None)));
        assert_eq!(c(FLAC), Some(("flac", None)));
        assert_eq!(c("ba"), None);
        assert_eq!(c("bv*[height=720]+ba/b[height=720]"), None);
        assert_eq!(c("opus:x"), None);
        let flac = Choice {
            label: "x".into(),
            selector: FLAC.into(),
            ext: "flac".into(),
            size: None,
            manifest_audio: None,
        };
        assert!(is_audio(&flac));
    }

    #[test]
    fn mp3_selectors_are_the_offered_ones_only() {
        assert_eq!(mp3_quality("mp3:0").as_deref(), Some("0"));
        assert_eq!(mp3_quality("mp3:192").as_deref(), Some("192K"));
        for other in [
            "mp3:64",
            "mp3:",
            "mp3:-1",
            "mp3:320; rm",
            "mp3:+192",
            "mp3:0320",
            "mp3:000",
            "mp3: 192",
            "MP3:192",
            "ba",
            "b[height=360]",
        ] {
            assert_eq!(mp3_quality(other), None, "{other}");
        }
    }

    #[test]
    fn plain_files_without_codec_or_resolution() {
        let json = r#"{"title": "Bunny", "formats": [
            {"format_id": "ogv", "ext": "ogv", "filesize": 100},
            {"format_id": "mp4", "ext": "mp4", "filesize": 200}]}"#;
        let v = parse(json.as_bytes()).unwrap();
        let c = choices(&v, false);
        let labels: Vec<&str> = c.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, ["OGV", "MP4"]);
        assert_eq!(c[1].selector, "mp4");
    }

    #[test]
    fn audio_without_codec_info_is_not_a_video_choice() {
        let json = r#"{"title": "T", "formats": [
            {"format_id": "773", "ext": "m4a", "filesize": 100},
            {"format_id": "140", "ext": "m4a", "vcodec": "none", "acodec": "mp4a", "filesize": 90},
            {"format_id": "18", "ext": "mp4", "height": 360, "vcodec": "avc1", "acodec": "mp4a", "filesize": 500}]}"#;
        let v = parse(json.as_bytes()).unwrap();
        let labels: Vec<String> = choices(&v, false).into_iter().map(|c| c.label).collect();
        assert_eq!(labels, ["360p MP4", "Audio only original M4A"]);
    }

    /// A page's subtitles (#68), as yt-dlp -J lists them: the uploader's by name, the chat
    /// replay left out; of the automatic ones only the spoken language's and the translations
    /// into the interface language and English, and none the uploader already has.
    #[test]
    fn subtitle_languages_worth_offering() {
        let json = r#"{"title": "T", "language": "en", "formats": [],
            "subtitles": {
                "live_chat": [{"ext": "json"}],
                "fr": [{"ext": "vtt", "name": "French"}, {"ext": "srt", "name": "French"}],
                "de": [{"ext": "vtt"}],
                "empty": []
            },
            "automatic_captions": {
                "en-orig": [{"ext": "vtt", "name": "English (Original)"}],
                "en": [{"ext": "vtt", "name": "English"}],
                "fr": [{"ext": "vtt", "name": "French"}],
                "ar": [{"ext": "vtt", "name": "Arabic"}],
                "ja": [{"ext": "vtt", "name": "Japanese"}],
                "zu": [{"ext": "vtt", "name": "Zulu"}]
            }}"#;
        let v = parse(json.as_bytes()).unwrap();
        let names: Vec<&str> = v.subtitles.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["de", "French"], "by name; no name: the code");
        assert_eq!(v.language.as_deref(), Some("en"));
        let offered: Vec<(String, bool)> = sub_choices(&v, "ar")
            .into_iter()
            .map(|c| (c.code, c.automatic))
            .collect();
        let want: Vec<(String, bool)> = [
            ("de", false),
            ("fr", false),
            ("ar", true),
            ("en", true),
            ("en-orig", true),
        ]
        .iter()
        .map(|(c, a)| (c.to_string(), *a))
        .collect();
        assert_eq!(offered, want);
        // A page without any: nothing to offer.
        let none = parse(br#"{"title": "T", "formats": []}"#).unwrap();
        assert!(sub_choices(&none, "en").is_empty());
    }

    #[test]
    fn bilibili_comments_are_separate_and_use_the_selected_parts_xml() {
        let metadata = |extractor, url| {
            serde_json::to_vec(&serde_json::json!({
                "extractor_key": extractor,
                "subtitles": {
                    "danmaku": [{"ext": "xml", "url": url}],
                    "en": [{"name": "English"}]
                }
            }))
            .unwrap()
        };
        let url = "https://comment.bilibili.com/123456.xml";
        let video = parse(&metadata("BiliBili", url)).unwrap();
        assert_eq!(video.danmaku.unwrap().as_str(), url);
        assert_eq!(video.subtitles.len(), 1);
        assert_eq!(video.subtitles[0].code, "en");
        assert!(parse(&metadata("Generic", url)).unwrap().danmaku.is_none());
        assert!(
            parse(&metadata(
                "BiliBili",
                "https://comment.bilibili.com.example/123456.xml"
            ))
            .unwrap()
            .danmaku
            .is_none()
        );
    }

    #[test]
    fn junk_is_not_a_video() {
        assert!(parse(b"not json").is_none());
    }
}
