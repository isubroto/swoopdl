//! Native transfers for selected HLS, DASH, and Smooth Streaming tracks and separate HTTP media.

use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use sdl_engine::{Destination, Download, Options, Request, download, naming, state};
use serde_json::Value;
use sha2::{Digest, Sha256};
use url::Url;

use super::{Progress, State, native, note, smooth};
use crate::proc;

const MAX_PLAYLIST: usize = 4 * 1024 * 1024;
const MAX_SEGMENTS: usize = 50_000;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

enum Source {
    Http(Url),
    Hls(Url),
    Dash(Vec<Url>),
    Smooth(Vec<Url>, smooth::Track),
}

struct Track {
    headers: HeaderMap,
    format_id: String,
    video: Option<bool>,
    audio: Option<bool>,
    language: Option<String>,
    size: Option<u64>,
}

pub(super) struct Selection {
    tracks: Vec<(Track, Source)>,
    ext: String,
    browser_user_agent: bool,
}

pub(super) fn selection(
    info: &Value,
    merge_ext: &str,
    browser_user_agent: bool,
) -> Option<Selection> {
    let selected = match info.get("requested_downloads") {
        Some(Value::Array(formats)) if formats.len() == 1 => &formats[0],
        Some(Value::Null) | None => info,
        _ => return None,
    };
    let formats = match selected
        .get("requested_formats")
        .filter(|formats| !formats.is_null())
        .or_else(|| info.get("requested_formats"))
    {
        Some(Value::Array(formats)) if formats.len() >= 2 => formats.as_slice(),
        Some(Value::Null) | None => std::slice::from_ref(selected),
        _ => return None,
    };
    let ext = if formats.len() >= 2 {
        merge_ext
    } else {
        selected["ext"].as_str()?
    };
    if !matches!(
        ext,
        "mp4" | "m4a" | "webm" | "mkv" | "aac" | "mp3" | "opus" | "ogg" | "ismv" | "isma"
    ) {
        return None;
    }
    let mut tracks = Vec::new();
    for format in formats {
        for metadata in [info, selected, format] {
            if metadata["is_live"].as_bool() == Some(true)
                || matches!(
                    metadata["live_status"].as_str(),
                    Some("is_live" | "is_upcoming" | "post_live")
                )
            {
                return None;
            }
        }
        let headers = media_headers([info, selected, format])?;
        let url = http_url(Url::parse(format["url"].as_str()?).ok()?)?;
        let source = match format["protocol"].as_str()? {
            "http" | "https" if formats.len() >= 2 => Source::Http(url),
            "m3u8" | "m3u8_native" => Source::Hls(url),
            "http_dash_segments" => Source::Dash(fragment_urls(format)?),
            "ism" => Source::Smooth(fragment_urls(format)?, smooth::Track::parse(format)?),
            _ => return None,
        };
        if matches!(ext, "ismv" | "isma") && !matches!(source, Source::Smooth(..)) {
            return None;
        }
        let video = format["vcodec"].as_str().map(|codec| codec != "none");
        let audio = format["acodec"].as_str().map(|codec| codec != "none");
        tracks.push((
            Track {
                headers,
                format_id: format["format_id"].as_str()?.into(),
                video,
                audio: audio.or_else(|| {
                    (matches!(source, Source::Hls(_)) && video == Some(false)).then_some(true)
                }),
                language: format["language"].as_str().map(str::to_owned),
                size: format["filesize"].as_u64(),
            },
            source,
        ));
    }
    if let [(video, _), audio @ ..] = tracks.as_slice()
        && !audio.is_empty()
        && (video.video != Some(true)
            || video.audio != Some(false)
            || audio
                .iter()
                .any(|(track, _)| track.video != Some(false) || track.audio != Some(true)))
    {
        return None;
    }
    Some(Selection {
        tracks,
        ext: ext.into(),
        browser_user_agent,
    })
}

pub(super) fn media_headers<'a>(
    metadata: impl IntoIterator<Item = &'a Value>,
) -> Option<HeaderMap> {
    let mut headers = HeaderMap::new();
    for metadata in metadata {
        if !matches!(&metadata["has_drm"], Value::Null | Value::Bool(false))
            || [
                "extra_param_to_segment_url",
                "extra_param_to_key_url",
                "hls_aes",
                "hls_media_playlist_data",
                "downloader_options",
            ]
            .iter()
            .any(|key| !metadata[*key].is_null())
        {
            return None;
        }
        if let Some(values) = metadata["http_headers"].as_object() {
            for (key, value) in values {
                let name = HeaderName::try_from(key.as_str()).ok()?;
                match name.as_str() {
                    "user-agent" | "referer" | "origin" | "accept" | "accept-language" => {
                        headers.insert(name, HeaderValue::from_str(value.as_str()?).ok()?);
                    }
                    // The HTTP engine controls encoding and byte range handling.
                    "accept-encoding" | "sec-fetch-mode" => {}
                    _ => return None,
                }
            }
        }
    }
    Some(headers)
}

pub(super) fn http_url(url: Url) -> Option<Url> {
    sdl_engine::download::is_mirror_url(&url).then_some(url)
}

fn fragment_urls(format: &Value) -> Option<Vec<Url>> {
    let fragments = format["fragments"].as_array()?;
    if fragments.is_empty() || fragments.len() > MAX_SEGMENTS {
        return None;
    }
    let base = format["fragment_base_url"]
        .as_str()
        .and_then(|base| Url::parse(base).ok());
    fragments
        .iter()
        .map(|fragment| {
            if !fragment["range"].is_null() || !fragment["byte_range"].is_null() {
                return None;
            }
            http_url(match fragment["url"].as_str() {
                Some(url) => Url::parse(url).ok()?,
                None => base.as_ref()?.join(fragment["path"].as_str()?).ok()?,
            })
        })
        .collect()
}

async fn hls_segments(
    url: Url,
    headers: &HeaderMap,
    options: &Options,
    progress: &Mutex<Progress>,
) -> Result<Vec<Url>> {
    let client = download::http_client(options, &url)?;
    let fetched = async {
        let mut response = client
            .get(url)
            .headers(headers.clone())
            .send()
            .await?
            .error_for_status()?;
        let base = response.url().clone();
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if chunk.len() > MAX_PLAYLIST.saturating_sub(bytes.len()) {
                return Err(io::Error::other("HLS playlist is too large").into());
            }
            bytes.extend_from_slice(&chunk);
        }
        media_playlist(&base, std::str::from_utf8(&bytes)?)
            .ok_or_else(|| io::Error::other("unsupported HLS media playlist").into())
    };
    tokio::select! {
        result = fetched => result,
        () = wait_until_stopped(progress) => Err(io::Error::from(io::ErrorKind::Interrupted).into()),
    }
}

fn media_playlist(base: &Url, text: &str) -> Option<Vec<Url>> {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    if lines.next()? != "#EXTM3U" {
        return None;
    }
    let mut segments = Vec::new();
    let mut duration = false;
    let mut has_media = false;
    let mut ended = false;
    for line in lines {
        let tag = line.split(':').next()?;
        match tag {
            "#EXTINF" if !duration && !ended => duration = true,
            "#EXT-X-ENDLIST" if !duration && !ended => ended = true,
            "#EXT-X-MAP" if segments.is_empty() && !duration && !ended => {
                let uri = line.strip_prefix("#EXT-X-MAP:URI=\"")?.strip_suffix('"')?;
                if uri.contains('"') {
                    return None;
                }
                segments.push(http_url(base.join(uri).ok()?)?);
            }
            "#EXT-X-KEY" if line == "#EXT-X-KEY:METHOD=NONE" => {}
            "#EXT-X-VERSION"
            | "#EXT-X-TARGETDURATION"
            | "#EXT-X-MEDIA-SEQUENCE"
            | "#EXT-X-DISCONTINUITY-SEQUENCE"
            | "#EXT-X-PLAYLIST-TYPE"
            | "#EXT-X-INDEPENDENT-SEGMENTS"
            | "#EXT-X-PROGRAM-DATE-TIME" => {}
            _ if line.starts_with("#EXT") => return None,
            _ if line.starts_with('#') => {}
            _ if duration && segments.len() < MAX_SEGMENTS => {
                segments.push(http_url(base.join(line).ok()?)?);
                duration = false;
                has_media = true;
            }
            _ => return None,
        }
    }
    (ended && has_media).then_some(segments)
}

async fn wait_until_stopped(progress: &Mutex<Progress>) {
    while !native::stopped(progress) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

pub(super) fn cache_path(dir: &Path, stem: &str, page: &str, selector: &str) -> PathBuf {
    let key =
        Sha256::digest(serde_json::to_vec(&(stem, page, selector)).expect("serializing strings"));
    dir.join(".sdl-media").join(hex::encode(key))
}

pub(super) fn discard(cache: &Path) {
    if let Ok(lock) = OpenOptions::new()
        .write(true)
        .open(cache.with_extension("lock"))
        && lock.lock().is_ok()
    {
        let _ = fs::remove_dir_all(cache);
    }
}

struct PreparedTrack {
    track: Track,
    pieces: Vec<Url>,
    fragmented: bool,
    smooth: Option<smooth::Track>,
}

pub(super) async fn transfer(
    selection: Selection,
    ffmpeg: &Path,
    dir: &Path,
    stem: &str,
    cache: &Path,
    options: Options,
    progress: &Mutex<Progress>,
) -> bool {
    note(
        progress,
        "Downloading the selected media tracks with the HTTP engine".into(),
    );
    match download(selection, ffmpeg, cache, dir, stem, options, progress).await {
        Ok(()) => true,
        Err(_) => native::fallback(
            progress,
            "Native media transfer failed. Retrying with yt-dlp.",
        ),
    }
}

async fn download(
    selection: Selection,
    ffmpeg: &Path,
    cache: &Path,
    dir: &Path,
    stem: &str,
    mut options: Options,
    progress: &Mutex<Progress>,
) -> Result<()> {
    fs::create_dir_all(cache.parent().expect("media cache has a parent"))?;
    // Keep the lock outside the removable cache so another job cannot open a new lock
    // while this job is still using the old one.
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(cache.with_extension("lock"))?;
    loop {
        check_running(progress)?;
        match lock.try_lock() {
            Ok(()) => break,
            Err(fs::TryLockError::WouldBlock) => {
                tokio::time::sleep(Duration::from_millis(100)).await
            }
            Err(error) => return Err(error.into()),
        }
    }
    let hook = options.on_file_created.take();
    options.mirrors.clear();
    options.checksum = None;
    options.unlocker = None;
    options.max_retries = options.max_retries.min(1);
    let result: Result<()> = async {
        let mut tracks = Vec::new();
        for (track, source) in selection.tracks {
            let fragmented = !matches!(source, Source::Http(_));
            let (pieces, smooth) = match source {
                Source::Http(url) => (vec![url], None),
                Source::Hls(url) => (
                    hls_segments(url, &track.headers, &options, progress).await?,
                    None,
                ),
                Source::Dash(segments) => (segments, None),
                Source::Smooth(segments, track) => (segments, Some(track)),
            };
            tracks.push(PreparedTrack {
                track,
                pieces,
                fragmented,
                smooth,
            });
        }
        prepare_cache(cache, &tracks, &selection.ext, selection.browser_user_agent)?;
        let inputs = download_tracks(cache, &tracks, options, progress).await?;
        check_running(progress)?;
        let mux_ext = match selection.ext.as_str() {
            "isma" => "m4a",
            "ismv" => "mp4",
            ext => ext,
        };
        let output = tempfile::Builder::new()
            .suffix(&format!(".{mux_ext}"))
            .tempfile_in(cache)?
            .into_temp_path();
        if let Some(hook) = hook {
            (hook.0)(&output);
        }
        progress.lock().unwrap().preview = None;
        progress.lock().unwrap().speed = 0.0;
        note(progress, "Remuxing the downloaded media".into());
        remux(
            ffmpeg,
            &inputs,
            tracks
                .iter()
                .map(|t| (t.track.video, t.track.audio, t.track.language.as_deref())),
            &output,
            || native::stopped(progress),
        )
        .await?;
        let mut p = progress.lock().unwrap();
        if p.state == State::Stopped {
            return Ok(());
        }
        let size = fs::metadata(&output)?.len();
        let name = naming::sanitize(&format!("{stem}.{}", selection.ext));
        let dest = naming::unique_path(dir, &name);
        output.persist_noclobber(&dest)?;
        p.downloaded = size;
        p.total = Some(size);
        p.speed = 0.0;
        p.state = State::Done(dest);
        Ok(())
    }
    .await;
    // A successful fallback discards the cache. If the network stays down, a later
    // attempt can still reuse the work already done by the HTTP engine.
    progress.lock().unwrap().preview = None;
    let transfer_failed = result
        .as_ref()
        .is_err_and(|error| error.is::<download::Error>() || error.is::<reqwest::Error>());
    if !native::stopped(progress) && !transfer_failed {
        let _ = fs::remove_dir_all(cache);
    }
    result
}

fn check_running(progress: &Mutex<Progress>) -> io::Result<()> {
    if native::stopped(progress) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    Ok(())
}

fn prepare_cache(
    cache: &Path,
    tracks: &[PreparedTrack],
    ext: &str,
    browser_user_agent: bool,
) -> Result<()> {
    let mut hash = Sha256::new();
    hash.update(serde_json::to_vec(&("media-v1", ext))?);
    for PreparedTrack {
        track,
        pieces,
        fragmented,
        smooth,
    } in tracks
    {
        hash.update(serde_json::to_vec(&(
            &track.format_id,
            track.video,
            track.audio,
            track.size,
            fragmented,
        ))?);
        let mut headers: Vec<_> = track
            .headers
            .iter()
            // yt-dlp rotates its default user agent on each lookup. Keep an explicit browser
            // agent in the fingerprint because the server may serve that browser different media.
            .filter(|(name, _)| browser_user_agent || name.as_str() != "user-agent")
            .map(|(name, value)| (name.as_str(), value.as_bytes()))
            .collect();
        headers.sort_unstable();
        hash.update(serde_json::to_vec(&headers)?);
        hash.update(serde_json::to_vec(
            &pieces.iter().map(Url::as_str).collect::<Vec<_>>(),
        )?);
        if let Some(smooth) = smooth {
            // A changed codec configuration or timescale invalidates cached fragments too.
            hash.update(smooth.header(1));
        }
    }
    let fingerprint = hex::encode(hash.finalize());
    let marker = cache.join("plan");
    if fs::read_to_string(&marker).as_deref().ok() != Some(fingerprint.as_str()) {
        if cache.exists() {
            fs::remove_dir_all(cache)?;
        }
        fs::create_dir(cache)?;
        fs::write(marker, fingerprint)?;
    }
    Ok(())
}

async fn download_tracks(
    cache: &Path,
    tracks: &[PreparedTrack],
    options: Options,
    progress: &Mutex<Progress>,
) -> Result<Vec<PathBuf>> {
    let total = tracks
        .iter()
        .try_fold(0_u64, |sum, t| sum.checked_add(t.track.size?));
    let mut inputs = Vec::new();
    let mut downloaded = 0_u64;
    let mut last = (Instant::now(), 0_u64);
    for (
        i,
        PreparedTrack {
            track,
            pieces,
            fragmented,
            smooth,
        },
    ) in tracks.iter().enumerate()
    {
        let mut paths = Vec::new();
        for (j, url) in pieces.iter().enumerate() {
            check_running(progress)?;
            let path = cache.join(format!("{i}-{j}.media"));
            let size = if let Ok(existing) = fs::metadata(&path) {
                existing.len()
            } else {
                let state = state::state_path(&path);
                let resume = state::ResumeState::load(&state)
                    .ok()
                    .filter(|saved| saved.url == *url && saved.dest == path)
                    .and_then(|_| {
                        Download::resume(state, track.headers.clone(), options.clone()).ok()
                    });
                let dl = resume.unwrap_or_else(|| {
                    Download::start(
                        Request {
                            url: url.clone(),
                            headers: track.headers.clone(),
                            dest: Destination::File(path.clone()),
                        },
                        options.clone(),
                    )
                });
                let outcome = native::wait(dl, progress, |snapshot| {
                    update(
                        progress,
                        total,
                        downloaded.saturating_add(snapshot.downloaded),
                        &mut last,
                    );
                })
                .await?;
                if outcome.path != path {
                    return Err(io::Error::other("unexpected media path").into());
                }
                outcome.size
            };
            if size == 0 || *fragmented && !fragment_header(&path)? {
                return Err(io::Error::other("unexpected media fragment").into());
            }
            if i == 0 && smooth.is_none() {
                progress.lock().unwrap().preview = Some(super::preview::Source::Pieces {
                    cache: cache.to_owned(),
                    count: j + 1,
                });
            }
            downloaded = downloaded.saturating_add(size);
            update(progress, total, downloaded, &mut last);
            paths.push(path);
        }
        let input = if let (None, [path]) = (smooth, paths.as_slice()) {
            path.clone()
        } else {
            let path = cache.join(format!("track-{i}.media"));
            let mut output = tokio::fs::File::create(&path).await?;
            if let (Some(smooth), Some(first)) = (smooth, paths.first()) {
                use tokio::io::AsyncWriteExt;
                output.write_all(&smooth.initialization(first)?).await?;
            }
            for piece in paths {
                check_running(progress)?;
                let mut input = tokio::fs::File::open(piece).await?;
                tokio::select! {
                    result = tokio::io::copy(&mut input, &mut output) => { result?; }
                    () = wait_until_stopped(progress) => return Err(io::Error::from(io::ErrorKind::Interrupted).into()),
                }
            }
            tokio::io::AsyncWriteExt::flush(&mut output).await?;
            path
        };
        inputs.push(input);
    }
    Ok(inputs)
}

pub(super) fn fragment_header(path: &Path) -> io::Result<bool> {
    let mut bytes = [0; 8];
    match fs::File::open(path)?.read_exact(&mut bytes) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
        Err(error) => return Err(error),
    }
    Ok(
        // MPEG-TS and packed audio, ISO BMFF initialization and media, or WebM.
        bytes[0] == 0x47
            || bytes.starts_with(b"ID3")
            || bytes[0] == 0xff && bytes[1] & 0xe0 == 0xe0
            || matches!(
                &bytes[4..],
                b"ftyp" | b"styp" | b"moov" | b"moof" | b"sidx" | b"emsg" | b"prft" | b"mdat"
            )
            || matches!(&bytes[..4], b"\x1a\x45\xdf\xa3" | b"\x1f\x43\xb6\x75"),
    )
}

fn update(
    progress: &Mutex<Progress>,
    total: Option<u64>,
    downloaded: u64,
    last: &mut (Instant, u64),
) {
    let mut p = progress.lock().unwrap();
    if p.state == State::Running {
        p.downloaded = downloaded;
        p.total = total.filter(|total| *total >= downloaded);
        let now = Instant::now();
        let elapsed = now.duration_since(last.0).as_secs_f64();
        if elapsed >= 0.25 {
            p.speed = downloaded.saturating_sub(last.1) as f64 / elapsed;
            *last = (now, downloaded);
        }
    }
}

pub(super) async fn remux<'a>(
    ffmpeg: &Path,
    inputs: &[PathBuf],
    codecs: impl IntoIterator<Item = (Option<bool>, Option<bool>, Option<&'a str>)>,
    output: &Path,
    cancelled: impl Fn() -> bool,
) -> Result<()> {
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-nostdin", "-v", "error", "-abort_on", "empty_output", "-y"]);
    for input in inputs {
        cmd.args([
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            "mov,matroska,webm,mpegts,aac,mp3,ogg,flac,wav,flv",
            "-i",
        ])
        .arg(input);
    }
    let mut audio_index = 0;
    for (index, (video, audio, language)) in codecs.into_iter().enumerate() {
        for (kind, present) in [('v', video), ('a', audio)] {
            if present != Some(false) {
                let optional = if present.is_none() { "?" } else { "" };
                cmd.arg("-map").arg(format!("{index}:{kind}:0{optional}"));
            }
        }
        if audio == Some(true) {
            if let Some(language) = language {
                cmd.arg(format!("-metadata:s:a:{audio_index}"))
                    .arg(format!("language={language}"));
            }
            audio_index += 1;
        }
    }
    cmd.args(["-sn", "-dn", "-c", "copy"]).arg(output);
    let mut child = proc::spawn(cmd, "ffmpeg")?;
    loop {
        if cancelled() {
            child.kill();
            child.child.wait()?;
            return Err(io::Error::from(io::ErrorKind::Interrupted).into());
        }
        if let Some(status) = child.child.try_wait()? {
            return if status.success() && fs::metadata(output)?.len() > 0 {
                Ok(())
            } else {
                Err(child.failure().into())
            };
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn progress() -> Mutex<Progress> {
        Mutex::new(Progress {
            state: State::Running,
            downloaded: 0,
            total: None,
            speed: 0.0,
            events: Vec::new(),
            side_files: Vec::new(),
            sub_problems: Vec::new(),
            preview: None,
        })
    }

    #[test]
    fn resolves_finite_hls_and_rejects_unsupported_playlists() {
        let base = Url::parse("https://example.test/hls/v/index?token=a").unwrap();
        let body = "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:2,\n../seg1.m4s?t=1\n#EXTINF:2,\n/seg2.m4s\n";
        let end = "#EXT-X-ENDLIST\n";
        let urls: Vec<_> = media_playlist(&base, &format!("{body}{end}"))
            .unwrap()
            .into_iter()
            .map(|url| url.to_string())
            .collect();
        assert_eq!(
            urls,
            [
                "https://example.test/hls/v/init.mp4",
                "https://example.test/hls/seg1.m4s?t=1",
                "https://example.test/seg2.m4s"
            ]
        );
        assert!(media_playlist(&base, body).is_none());
        for unsupported in [
            "#EXT-X-KEY:METHOD=AES-128,URI=\"key\"",
            "#EXT-X-BYTERANGE:5@4",
            "#EXT-X-DISCONTINUITY",
            "#EXT-X-STREAM-INF:BANDWIDTH=1",
        ] {
            let playlist = body.replacen("#EXTINF", &format!("{unsupported}\n#EXTINF"), 1);
            assert!(media_playlist(&base, &format!("{playlist}{end}")).is_none());
        }
    }

    #[test]
    fn selects_clear_smooth_streaming_with_absolute_fragment_urls() {
        let mut format = serde_json::json!({
            "protocol": "ism", "ext": "isma", "format_id": "audio-69",
            "url": "https://example.test/video.ism/Manifest?ticket=manifest",
            "has_drm": false, "vcodec": "none", "acodec": "AACL",
            "fragments": [{"url": "https://example.test/audio?ticket=fragment"}],
            "_download_params": {
                "stream_type": "audio", "fourcc": "AACL",
                "duration": 10000000, "timescale": 10000000,
                "sampling_rate": 48000, "channels": 2, "codec_private_data": "1190"
            }
        });
        let selected = selection(&format, "mp4", false).unwrap();
        assert_eq!(selected.ext, "isma");
        let Source::Smooth(urls, _) = &selected.tracks[0].1 else {
            panic!("expected Smooth Streaming");
        };
        assert_eq!(urls[0].query(), Some("ticket=fragment"));
        for (key, value) in [
            ("has_drm", serde_json::json!(true)),
            ("is_live", serde_json::json!(true)),
            ("http_headers", serde_json::json!({"Cookie": "session=1"})),
            ("fragments", serde_json::json!([{"url": "file:///audio"}])),
            ("fragments", serde_json::json!([])),
            ("_download_params", serde_json::json!({"fourcc": "WMA"})),
        ] {
            let mut rejected = format.clone();
            rejected[key] = value;
            assert!(selection(&rejected, "mp4", false).is_none(), "{key}");
        }
        format["_download_params"]["codec_private_data"] = Value::Null;
        assert!(selection(&format, "mp4", false).is_some());
    }

    #[tokio::test]
    async fn stopped_transfer_reuses_finished_pieces_for_the_same_plan() {
        let files = tempfile::tempdir().unwrap();
        let output = tempfile::tempdir().unwrap();
        let init = b"\0\0\0\x08ftyp";
        let mut segment = vec![b's'; 256 * 1024];
        segment[..8].copy_from_slice(b"\0\0\0\x08styp");
        fs::write(files.path().join("init"), init).unwrap();
        fs::write(files.path().join("segment"), &segment).unwrap();
        let server = sdl_labserver::LabServer::start(sdl_labserver::Config {
            files: Some(files.path().to_owned()),
            ..Default::default()
        })
        .await
        .unwrap();
        let pieces = ["/files/init", "/files/segment"]
            .map(|path| Url::parse(&server.url(path)).unwrap())
            .to_vec();
        let mut tracks = [PreparedTrack {
            track: Track {
                headers: HeaderMap::new(),
                format_id: "selected".into(),
                video: Some(true),
                audio: Some(false),
                language: None,
                size: None,
            },
            pieces,
            fragmented: true,
            smooth: None,
        }];
        let cache = output.path().join("cache");
        tracks[0]
            .track
            .headers
            .insert("user-agent", HeaderValue::from_static("yt-dlp/first"));
        prepare_cache(&cache, &tracks, "mp4", false).unwrap();
        let first = progress();
        let options = Options {
            max_connections: 1,
            ..Options::default()
        };
        let slow = Options {
            speed_limit: Some(1024),
            ..options.clone()
        };
        let stop = async {
            while !cache.join("0-0.media").exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            first.lock().unwrap().state = State::Stopped;
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(download_tracks(&cache, &tracks, slow, &first), stop)
        })
        .await
        .unwrap();
        assert!(result.is_err());
        assert!(!cache.join("0-1.media").exists());

        tokio::time::timeout(Duration::from_secs(5), server.settled())
            .await
            .unwrap();
        let init_requests = || {
            server
                .log()
                .iter()
                .filter(|entry| entry.path == "/files/init")
                .count()
        };
        let before = init_requests();
        assert!(before > 0);
        tracks[0]
            .track
            .headers
            .insert("user-agent", HeaderValue::from_static("yt-dlp/second"));
        prepare_cache(&cache, &tracks, "mp4", false).unwrap();
        let resumed = progress();
        let paths = tokio::time::timeout(
            Duration::from_secs(5),
            download_tracks(&cache, &tracks, options, &resumed),
        )
        .await
        .unwrap()
        .unwrap();
        let content = fs::read(&paths[0]).unwrap();
        assert_eq!(&content[..init.len()], init);
        assert_eq!(&content[init.len()..], segment);
        assert_eq!(
            content.len() as u64,
            resumed.into_inner().unwrap().downloaded
        );
        assert_eq!(init_requests(), before);

        tracks[0].pieces[0].set_query(Some("version=2"));
        prepare_cache(&cache, &tracks, "mp4", false).unwrap();
        assert!(!cache.join("0-0.media").exists());
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires yt-dlp, ffmpeg and ffprobe"]
    async fn manifest_audio_selection_survives_native_and_helper_downloads() {
        let yt_dlp = PathBuf::from(std::env::var_os("SDL_LIVE_YTDLP").unwrap());
        let ffmpeg = PathBuf::from(std::env::var_os("SDL_LIVE_FFMPEG").unwrap());
        let ffprobe = ffmpeg.with_file_name(format!("ffprobe{}", std::env::consts::EXE_SUFFIX));
        let files = tempfile::tempdir().unwrap();
        let output = tempfile::tempdir().unwrap();
        for (manifest, extra) in [
            ("tracks.mpd", &["-f", "dash", "-seg_duration", "1"][..]),
            (
                "rendition-%v.m3u8",
                &[
                    "-f",
                    "hls",
                    "-hls_time",
                    "1",
                    "-master_pl_name",
                    "tracks.m3u8",
                    "-var_stream_map",
                    "v:0,agroup:sound a:0,agroup:sound,language:eng a:1,agroup:sound,language:fra",
                ][..],
            ),
        ] {
            assert!(
                Command::new(&ffmpeg)
                    .current_dir(files.path())
                    .args([
                        "-v",
                        "error",
                        "-f",
                        "lavfi",
                        "-i",
                        "testsrc2=duration=2:size=128x96:rate=10",
                        "-f",
                        "lavfi",
                        "-i",
                        "sine=frequency=440:duration=2",
                        "-f",
                        "lavfi",
                        "-i",
                        "sine=frequency=880:duration=2",
                        "-map",
                        "0:v",
                        "-map",
                        "1:a",
                        "-map",
                        "2:a",
                        "-metadata:s:a:0",
                        "language=eng",
                        "-metadata:s:a:1",
                        "language=fra",
                        "-c:v",
                        "libx264",
                        "-g",
                        "10",
                        "-c:a",
                        "aac",
                    ])
                    .args(extra)
                    .arg(manifest)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let master = files.path().join("tracks.m3u8");
        let playlist = fs::read_to_string(&master).unwrap();
        fs::write(
            &master,
            playlist.replace("NAME=\"audio_2\"", "NAME=\"Director's commentary\""),
        )
        .unwrap();
        let server = sdl_labserver::LabServer::start(sdl_labserver::Config {
            files: Some(files.path().to_owned()),
            ..Default::default()
        })
        .await
        .unwrap();
        for manifest in ["tracks.mpd", "tracks.m3u8"] {
            let url = server.url(&format!("/files/{manifest}"));
            let (info, _) = super::super::look_up(&yt_dlp, &url, &[], None).unwrap();
            let video = crate::resolve::parse(&serde_json::to_vec(&info).unwrap()).unwrap();
            let audio = crate::resolve::choices(&video, true)
                .into_iter()
                .find_map(|choice| choice.manifest_audio)
                .unwrap_or_else(|| panic!("{manifest}: {info:#}"));
            assert_eq!(audio.tracks.len(), 2, "{manifest}");
            let french = audio
                .tracks
                .iter()
                .find(|track| track.label.contains("fra"))
                .unwrap();
            if manifest.ends_with(".m3u8") {
                assert!(french.label.contains("Director's commentary"));
            }
            for (native, tracks) in [
                (true, &[][..]),
                (true, std::slice::from_ref(french)),
                (true, audio.tracks.as_slice()),
                (false, audio.tracks.as_slice()),
            ] {
                let choice = audio.choice(tracks);
                let job = super::super::VideoJob::start_with_native(
                    &yt_dlp,
                    &url,
                    &choice.selector,
                    output.path(),
                    &format!("{manifest}-{native}-{}", tracks.len()),
                    None,
                    Some(&ffmpeg),
                    choice.size,
                    &Default::default(),
                    &Default::default(),
                    Default::default(),
                    native.then(|| (tokio::runtime::Handle::current(), Options::default())),
                )
                .unwrap();
                let finished = tokio::time::timeout(Duration::from_secs(30), async {
                    loop {
                        let p = job.progress();
                        if p.state != State::Running {
                            break p;
                        }
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                })
                .await
                .unwrap();
                assert_eq!(
                    finished
                        .events
                        .iter()
                        .any(|(_, event)| event == "Remuxing the downloaded media"),
                    native,
                    "{manifest}: {finished:?}"
                );
                let State::Done(path) = finished.state else {
                    panic!("{manifest}: {finished:?}");
                };
                assert_eq!(path.extension().unwrap(), choice.ext.as_str());
                let streams = Command::new(&ffprobe)
                    .args([
                        "-v",
                        "error",
                        "-show_entries",
                        "stream=codec_type:stream_tags=language",
                        "-of",
                        "json",
                    ])
                    .arg(path)
                    .output()
                    .unwrap();
                assert!(streams.status.success());
                let streams: Value = serde_json::from_slice(&streams.stdout).unwrap();
                let streams = streams["streams"].as_array().unwrap();
                assert_eq!(streams[0]["codec_type"], "video");
                assert_eq!(streams.len(), 1 + tracks.len(), "{manifest}: {streams:?}");
                if tracks.len() == 1 {
                    assert_eq!(streams[1]["tags"]["language"], "fra", "{manifest}");
                }
            }
        }
    }

    /// Requires SDL_LIVE_YTDLP and SDL_LIVE_FFMPEG, like the other helper tests.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires yt-dlp and ffmpeg with H.264/AAC encoders"]
    async fn native_adaptive_job_remuxes_playable_hls_dash_and_smooth_streaming() {
        let yt_dlp = PathBuf::from(std::env::var_os("SDL_LIVE_YTDLP").unwrap());
        let ffmpeg = PathBuf::from(std::env::var_os("SDL_LIVE_FFMPEG").unwrap());
        let files = tempfile::tempdir().unwrap();
        let output = tempfile::tempdir().unwrap();
        for (manifest, flags) in [
            ("video.m3u8", &["-f", "hls", "-hls_time", "1"][..]),
            ("video.mpd", &["-f", "dash", "-seg_duration", "1"][..]),
            (
                "video.ism",
                &["-f", "smoothstreaming", "-min_frag_duration", "900000"][..],
            ),
            (
                "split-%v.m3u8",
                &[
                    "-f",
                    "hls",
                    "-hls_time",
                    "1",
                    "-map",
                    "0:v",
                    "-map",
                    "1:a",
                    "-var_stream_map",
                    "v:0,agroup:aud a:0,agroup:aud",
                    "-master_pl_name",
                    "split.m3u8",
                ][..],
            ),
        ] {
            let generated = Command::new(&ffmpeg)
                .current_dir(files.path())
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=duration=3:size=128x96:rate=10",
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=frequency=440:duration=3",
                    "-c:v",
                    "libx264",
                    "-g",
                    "10",
                    "-c:a",
                    "aac",
                ])
                .args(flags)
                .arg(manifest)
                .status()
                .unwrap();
            assert!(generated.success());
        }
        let smooth = files.path().join("video.ism");
        let manifest = smooth.join("Manifest");
        let xml = fs::read_to_string(&manifest).unwrap();
        // The FFmpeg fixture can have nonzero starting timestamps from encoder delay.
        // Record the actual chunk timestamps explicitly in the manifest we serve.
        let mut timestamps = Vec::new().into_iter();
        let mut lines = Vec::new();
        for line in xml.lines() {
            if line.starts_with("<QualityLevel ") {
                let bitrate = line
                    .split_once("Bitrate=\"")
                    .unwrap()
                    .1
                    .split('"')
                    .next()
                    .unwrap();
                let mut starts: Vec<u64> =
                    fs::read_dir(smooth.join(format!("QualityLevels({bitrate})")))
                        .unwrap()
                        .map(|path| path.unwrap().file_name().into_string().unwrap())
                        .filter(|name| name.starts_with("Fragments("))
                        .map(|name| {
                            name.split_once('=')
                                .unwrap()
                                .1
                                .trim_end_matches(')')
                                .parse()
                                .unwrap()
                        })
                        .collect();
                starts.sort_unstable();
                timestamps = starts.into_iter();
            }
            let line = if let Some(attributes) = line.strip_prefix("<c ") {
                format!("<c t=\"{}\" {attributes}", timestamps.next().unwrap())
            } else {
                line.replace("{start time})\"", "{start time})?ticket=fixture\"")
            };
            lines.push(line);
        }
        fs::write(&manifest, lines.join("\n")).unwrap();
        let server = sdl_labserver::LabServer::start(sdl_labserver::Config {
            files: Some(files.path().to_owned()),
            ..Default::default()
        })
        .await
        .unwrap();
        for (manifest, selector, ext, maps) in [
            (
                "video.m3u8",
                "b",
                "mp4",
                &["-map", "0:v:0", "-map", "0:a:0"][..],
            ),
            (
                "split.m3u8",
                "bv+ba",
                "mp4",
                &["-map", "0:v:0", "-map", "0:a:0"][..],
            ),
            (
                "video.mpd",
                "bv+ba",
                "mp4",
                &["-map", "0:v:0", "-map", "0:a:0"][..],
            ),
            (
                "video.ism/Manifest",
                "bv+ba",
                "mp4",
                &["-map", "0:v:0", "-map", "0:a:0"][..],
            ),
            ("video.ism/Manifest", "bv", "ismv", &["-map", "0:v:0"][..]),
            ("video.ism/Manifest", "ba", "isma", &["-map", "0:a:0"][..]),
        ] {
            let stem = format!("{}-{ext}", manifest.replace(['.', '/'], "-"));
            let url = server.url(&format!("/files/{manifest}"));
            let start = |options| {
                super::super::VideoJob::start_with_native(
                    &yt_dlp,
                    &url,
                    selector,
                    output.path(),
                    &stem,
                    None,
                    Some(&ffmpeg),
                    None,
                    &Default::default(),
                    &Default::default(),
                    Default::default(),
                    Some((tokio::runtime::Handle::current(), options)),
                )
                .unwrap()
            };
            let resumed_piece = if manifest.ends_with("/Manifest") && selector == "bv+ba" {
                let checkpoint = cache_path(output.path(), &stem, &url, selector);
                let (info, _) = super::super::look_up(&yt_dlp, &url, &[], Some(selector)).unwrap();
                let media = selection(&info, "mp4", false).unwrap();
                let Source::Smooth(fragments, _) = &media.tracks[0].1 else {
                    panic!("expected a Smooth Streaming video track")
                };
                let path = fragments[0].path().to_owned();
                let stopped = start(Options {
                    max_connections: 1,
                    speed_limit: Some(8192),
                    ..Options::default()
                });
                tokio::time::timeout(Duration::from_secs(20), async {
                    while !checkpoint.join("0-0.media").is_file() {
                        assert_eq!(
                            stopped.progress().state,
                            State::Running,
                            "{:?}",
                            stopped.progress()
                        );
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                })
                .await
                .unwrap();
                stopped.stop();
                assert!(super::super::VideoJob::has_native_resume(
                    &output.path().join(&stem),
                    &url,
                    selector,
                ));
                tokio::time::timeout(Duration::from_secs(10), server.settled())
                    .await
                    .unwrap();
                let entries = server.log();
                let count = entries.iter().filter(|entry| entry.path == path).count();
                assert!(count > 0, "{path}: {entries:?}");
                Some((path, count))
            } else {
                None
            };
            let preview = matches!(manifest, "video.m3u8" | "video.mpd");
            let job = start(Options {
                speed_limit: preview.then_some(8192),
                ..Options::default()
            });
            let mut played = false;
            let finished = tokio::time::timeout(Duration::from_secs(30), async {
                loop {
                    let p = job.progress();
                    if p.state != State::Running {
                        break p;
                    }
                    if preview
                        && !played
                        && let Some(source @ super::super::preview::Source::Pieces { count, .. }) =
                            &p.preview
                        && *count >= if manifest == "video.mpd" { 2 } else { 1 }
                    {
                        let sample = source.snapshot(&Default::default()).unwrap();
                        let frames = Command::new(&ffmpeg)
                            .args(["-v", "error", "-i"])
                            .arg(sample.path())
                            .args(["-frames:v", "1", "-f", "rawvideo", "-"])
                            .output()
                            .unwrap();
                        assert!(!frames.stdout.is_empty(), "{manifest}: {:?}", frames.stderr);
                        played = true;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            })
            .await
            .unwrap();
            assert!(!preview || played, "{manifest}: no preview during transfer");
            assert!(
                finished
                    .events
                    .iter()
                    .any(|(_, text)| text == "Remuxing the downloaded media"),
                "{manifest}: {finished:?}, requests: {:?}",
                server.log()
            );
            assert!(
                !finished
                    .events
                    .iter()
                    .any(|(_, text)| text.contains("Retrying with yt-dlp")),
                "{manifest}: {finished:?}"
            );
            let State::Done(path) = finished.state else {
                panic!("{manifest}: {finished:?}")
            };
            assert_eq!(path.extension().unwrap(), ext);
            if let Some((path, count)) = resumed_piece {
                server.settled().await;
                assert_eq!(
                    server
                        .log()
                        .iter()
                        .filter(|entry| entry.path == path)
                        .count(),
                    count
                );
            }
            let decoded = Command::new(&ffmpeg)
                .args(["-v", "error", "-xerror", "-i"])
                .arg(path)
                .args(maps)
                .args(["-f", "null", "-"])
                .status()
                .unwrap();
            assert!(decoded.success(), "{manifest}");
        }
    }
}
