//! Native transfers for selected HLS/DASH streams and separate HTTP media tracks.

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

use super::{Progress, State, native, note};
use crate::proc;

const MAX_PLAYLIST: usize = 4 * 1024 * 1024;
const MAX_SEGMENTS: usize = 50_000;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

enum Source {
    Http(Url),
    Hls(Url),
    Dash(Vec<Url>),
}

struct Track {
    headers: HeaderMap,
    format_id: String,
    video: Option<bool>,
    audio: Option<bool>,
    size: Option<u64>,
}

pub(super) struct Selection {
    tracks: Vec<(Track, Source)>,
    ext: String,
}

pub(super) fn selection(info: &Value) -> Option<Selection> {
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
        Some(Value::Array(formats)) if formats.len() == 2 => formats.as_slice(),
        Some(Value::Null) | None => std::slice::from_ref(selected),
        _ => return None,
    };
    let ext = if formats.len() == 2 {
        "mp4" // Match the existing yt-dlp merge-container choice.
    } else {
        selected["ext"].as_str()?
    };
    if !matches!(
        ext,
        "mp4" | "m4a" | "webm" | "mkv" | "aac" | "mp3" | "opus" | "ogg"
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
            "http" | "https" if formats.len() == 2 => Source::Http(url),
            "m3u8" | "m3u8_native" => Source::Hls(url),
            "http_dash_segments" => Source::Dash(dash_segments(format)?),
            _ => return None,
        };
        tracks.push((
            Track {
                headers,
                format_id: format["format_id"].as_str()?.into(),
                video: format["vcodec"].as_str().map(|codec| codec != "none"),
                audio: format["acodec"].as_str().map(|codec| codec != "none"),
                size: format["filesize"].as_u64(),
            },
            source,
        ));
    }
    if let [(video, _), (audio, _)] = tracks.as_slice()
        && (video.video != Some(true)
            || video.audio != Some(false)
            || audio.video != Some(false)
            || audio.audio != Some(true))
    {
        return None;
    }
    Some(Selection {
        tracks,
        ext: ext.into(),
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

fn dash_segments(format: &Value) -> Option<Vec<Url>> {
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
            let pieces = match source {
                Source::Http(url) => vec![url],
                Source::Hls(url) => hls_segments(url, &track.headers, &options, progress).await?,
                Source::Dash(segments) => segments,
            };
            tracks.push(PreparedTrack {
                track,
                pieces,
                fragmented,
            });
        }
        prepare_cache(cache, &tracks, &selection.ext)?;
        let inputs = download_tracks(cache, &tracks, options, progress).await?;
        check_running(progress)?;
        let output = tempfile::Builder::new()
            .suffix(&format!(".{}", selection.ext))
            .tempfile_in(cache)?
            .into_temp_path();
        if let Some(hook) = hook {
            (hook.0)(&output);
        }
        progress.lock().unwrap().speed = 0.0;
        note(progress, "Remuxing the downloaded media".into());
        remux(
            ffmpeg,
            &inputs,
            tracks.iter().map(|t| (t.track.video, t.track.audio)),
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

fn prepare_cache(cache: &Path, tracks: &[PreparedTrack], ext: &str) -> Result<()> {
    let mut hash = Sha256::new();
    hash.update(serde_json::to_vec(&("media-v1", ext))?);
    for PreparedTrack {
        track,
        pieces,
        fragmented,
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
            .map(|(name, value)| (name.as_str(), value.as_bytes()))
            .collect();
        headers.sort_unstable();
        hash.update(serde_json::to_vec(&headers)?);
        hash.update(serde_json::to_vec(
            &pieces.iter().map(Url::as_str).collect::<Vec<_>>(),
        )?);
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
            downloaded = downloaded.saturating_add(size);
            update(progress, total, downloaded, &mut last);
            paths.push(path);
        }
        let input = if let [path] = paths.as_slice() {
            path.clone()
        } else {
            let path = cache.join(format!("track-{i}.media"));
            let mut output = tokio::fs::File::create(&path).await?;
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

pub(super) async fn remux(
    ffmpeg: &Path,
    inputs: &[PathBuf],
    codecs: impl IntoIterator<Item = (Option<bool>, Option<bool>)>,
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
    for (index, (video, audio)) in codecs.into_iter().enumerate() {
        for (kind, present) in [('v', video), ('a', audio)] {
            if present != Some(false) {
                let optional = if present.is_none() { "?" } else { "" };
                cmd.arg("-map").arg(format!("{index}:{kind}:0{optional}"));
            }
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
                size: None,
            },
            pieces,
            fragmented: true,
        }];
        let cache = output.path().join("cache");
        prepare_cache(&cache, &tracks, "mp4").unwrap();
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
        prepare_cache(&cache, &tracks, "mp4").unwrap();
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
        prepare_cache(&cache, &tracks, "mp4").unwrap();
        assert!(!cache.join("0-0.media").exists());
    }

    /// Requires SDL_LIVE_YTDLP and SDL_LIVE_FFMPEG, like the other helper tests.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires yt-dlp and ffmpeg with H.264/AAC encoders"]
    async fn native_adaptive_job_remuxes_playable_hls_and_dash() {
        let yt_dlp = PathBuf::from(std::env::var_os("SDL_LIVE_YTDLP").unwrap());
        let ffmpeg = PathBuf::from(std::env::var_os("SDL_LIVE_FFMPEG").unwrap());
        let files = tempfile::tempdir().unwrap();
        let output = tempfile::tempdir().unwrap();
        for (manifest, flags) in [
            ("video.m3u8", &["-f", "hls", "-hls_time", "1"][..]),
            ("video.mpd", &["-f", "dash", "-seg_duration", "1"][..]),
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
        let server = sdl_labserver::LabServer::start(sdl_labserver::Config {
            files: Some(files.path().to_owned()),
            ..Default::default()
        })
        .await
        .unwrap();
        for (manifest, selector) in [
            ("video.m3u8", "b"),
            ("split.m3u8", "bv+ba"),
            ("video.mpd", "bv+ba"),
        ] {
            let stem = manifest.replace('.', "-");
            let job = super::super::VideoJob::start_with_native(
                &yt_dlp,
                &server.url(&format!("/files/{manifest}")),
                selector,
                output.path(),
                &stem,
                None,
                Some(&ffmpeg),
                None,
                &Default::default(),
                &Default::default(),
                Default::default(),
                Some((tokio::runtime::Handle::current(), Options::default())),
            )
            .unwrap();
            let finished = tokio::time::timeout(Duration::from_secs(30), async {
                loop {
                    let p = job.progress();
                    if p.state != State::Running {
                        break p;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            })
            .await
            .unwrap();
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
            let decoded = Command::new(&ffmpeg)
                .args(["-v", "error", "-xerror", "-i"])
                .arg(path)
                .args(["-map", "0:v:0", "-map", "0:a:0", "-f", "null", "-"])
                .status()
                .unwrap();
            assert!(decoded.success(), "{manifest}");
        }
    }
}
