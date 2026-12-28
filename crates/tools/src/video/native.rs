use std::io::Read;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use reqwest::header::{HeaderMap, HeaderValue, USER_AGENT};
use sdl_engine::{Destination, Download, Options, Request, download, naming};
use serde_json::Value;
use url::Url;

use super::{Progress, State, note};

pub(super) struct Stream {
    url: Url,
    ext: String,
    size: Option<u64>,
    user_agent: Option<String>,
}

/// A single muxed file or direct audio selection. Leave manifests and post-processing to yt-dlp.
pub(super) fn direct_stream(info: &Value) -> Option<Stream> {
    if info.get("requested_formats").is_some_and(|v| !v.is_null())
        || info["is_live"].as_bool() == Some(true)
        || matches!(
            info["live_status"].as_str(),
            Some("is_live" | "is_upcoming" | "post_live")
        )
    {
        return None;
    }
    let format = match info.get("requested_downloads") {
        Some(Value::Array(formats)) if formats.len() == 1 => &formats[0],
        Some(Value::Null) | None => info,
        _ => return None,
    };
    if format
        .get("requested_formats")
        .is_some_and(|v| !v.is_null())
        || format["has_drm"].as_bool() == Some(true)
        || info["has_drm"].as_bool() == Some(true)
        || !matches!(format["protocol"].as_str(), Some("http" | "https"))
    {
        return None;
    }
    let url = Url::parse(format["url"].as_str()?).ok()?;
    if !sdl_engine::download::is_mirror_url(&url) {
        return None;
    }
    let ext = format["ext"].as_str()?;
    if !matches!(
        ext,
        "mp4"
            | "webm"
            | "mkv"
            | "mov"
            | "m4v"
            | "m4a"
            | "opus"
            | "ogg"
            | "oga"
            | "aac"
            | "mp3"
            | "flac"
            | "wav"
            | "flv"
            | "3gp"
    ) {
        return None;
    }
    let headers = format["http_headers"]
        .as_object()
        .or_else(|| info["http_headers"].as_object());
    if [info, format].into_iter().any(|value| {
        value["http_headers"].as_object().is_some_and(|headers| {
            headers.keys().any(|key| {
                matches!(
                    key.to_ascii_lowercase().as_str(),
                    "cookie" | "authorization" | "proxy-authorization"
                )
            })
        })
    }) {
        return None;
    }
    let user_agent = headers.and_then(|headers| {
        headers.iter().find_map(|(key, value)| {
            key.eq_ignore_ascii_case("user-agent")
                .then(|| value.as_str().map(str::to_owned))
                .flatten()
        })
    });
    Some(Stream {
        url,
        ext: ext.into(),
        size: format["filesize"].as_u64(),
        user_agent,
    })
}

pub(super) fn stopped(progress: &Mutex<Progress>) -> bool {
    progress.lock().unwrap().state == State::Stopped
}

/// Returns true when the job finished or was stopped. A failed native attempt leaves yt-dlp
/// free to use its normal output path and resume files.
pub(super) async fn transfer(
    stream: Stream,
    dir: &Path,
    stem: &str,
    options: Options,
    progress: &Mutex<Progress>,
) -> bool {
    match download(stream, dir, stem, options, progress).await {
        Ok(()) => true,
        Err(_) if stopped(progress) => true,
        Err(_) => fallback(
            progress,
            "Direct video transfer failed. Retrying with yt-dlp.",
        ),
    }
}

pub(super) fn fallback(progress: &Mutex<Progress>, message: &str) -> bool {
    {
        let mut p = progress.lock().unwrap();
        p.preview = None;
        if p.state == State::Stopped {
            return true;
        }
        p.downloaded = 0;
        p.total = None;
        p.speed = 0.0;
    }
    note(progress, message.into());
    false
}

async fn download(
    stream: Stream,
    dir: &Path,
    stem: &str,
    mut options: Options,
    progress: &Mutex<Progress>,
) -> Result<(), Box<dyn std::error::Error>> {
    if stopped(progress) {
        return Ok(());
    }
    let name = naming::sanitize(&format!("{stem}.{}", stream.ext));
    let stage = tempfile::Builder::new()
        .prefix(".sdl-video-")
        .tempdir_in(dir)?;
    let mut headers = HeaderMap::new();
    if let Some(agent) = stream
        .user_agent
        .and_then(|agent| HeaderValue::from_str(&agent).ok())
    {
        headers.insert(USER_AGENT, agent);
    }
    options.max_retries = options.max_retries.min(1);
    let dl = Download::start(
        Request {
            url: stream.url,
            headers,
            dest: Destination::File(stage.path().join(format!("stream.{}", stream.ext))),
        },
        options,
    );
    let mut last = (Instant::now(), 0_u64);
    let outcome = wait(dl, progress, |snapshot| {
        let now = Instant::now();
        {
            let mut p = progress.lock().unwrap();
            if p.state == State::Running {
                p.preview = super::preview::Source::partial(&snapshot);
                p.downloaded = snapshot.downloaded;
                p.total = snapshot.size.or(stream.size);
                let elapsed = now.duration_since(last.0).as_secs_f64();
                if elapsed >= 0.25 {
                    p.speed = snapshot.downloaded.saturating_sub(last.1) as f64 / elapsed;
                    last = (now, snapshot.downloaded);
                }
            }
        }
    })
    .await?;
    let mut p = progress.lock().unwrap();
    if p.state == State::Stopped {
        return Ok(());
    }
    if stream.size.is_some_and(|size| size != outcome.size)
        || !media_header(&outcome.path, &stream.ext)?
    {
        return Err(std::io::Error::other("unexpected video content").into());
    }
    let dest = naming::unique_path(dir, &name);
    tempfile::TempPath::try_from_path(outcome.path)?.persist_noclobber(&dest)?;
    p.downloaded = outcome.size;
    p.total = Some(outcome.size);
    p.speed = 0.0;
    p.state = State::Done(dest);
    Ok(())
}

pub(super) async fn wait(
    dl: Download,
    progress: &Mutex<Progress>,
    mut update: impl FnMut(download::Snapshot),
) -> Result<download::Outcome, download::Error> {
    loop {
        if stopped(progress) {
            dl.cancel();
        }
        let snapshot = dl.snapshot();
        if matches!(
            snapshot.state,
            download::State::Done | download::State::Failed | download::State::Cancelled
        ) {
            return dl.wait().await;
        }
        update(snapshot);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn media_header(path: &Path, ext: &str) -> std::io::Result<bool> {
    let mut header = [0; 12];
    let mut file = std::fs::File::open(path)?;
    match file.read_exact(&mut header) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(false),
        Err(error) => return Err(error),
    }
    let matches = match ext {
        "mp4" | "mov" | "m4v" | "m4a" | "3gp" => {
            matches!(&header[4..8], b"ftyp" | b"moov" | b"mdat" | b"wide")
        }
        "webm" | "mkv" => header.starts_with(b"\x1a\x45\xdf\xa3"),
        "opus" | "ogg" | "oga" => header.starts_with(b"OggS"),
        "flac" => header.starts_with(b"fLaC"),
        "wav" => header.starts_with(b"RIFF") && &header[8..12] == b"WAVE",
        "flv" => header.starts_with(b"FLV"),
        "aac" | "mp3" => {
            header.starts_with(b"ID3") || header[0] == 0xff && header[1] & 0xe0 == 0xe0
        }
        _ => false,
    };
    Ok(matches)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn stream(url: &str) -> Value {
        json!({ "url": url, "ext": "mp4", "protocol": "http", "format_id": "18" })
    }

    #[test]
    fn only_one_eligible_direct_selection_uses_the_engine() {
        let direct = stream("http://example.test/file.mp4");
        assert!(direct_stream(&json!({"requested_downloads": [direct.clone()]})).is_some());
        assert!(
            direct_stream(&json!({"requested_formats": [direct.clone(), direct.clone()]}))
                .is_none()
        );
        for (field, value) in [
            ("protocol", json!("m3u8_native")),
            ("protocol", json!("http_dash_segments")),
            ("is_live", json!(true)),
            ("has_drm", json!(true)),
            ("http_headers", json!({"Cookie": "session=private"})),
            ("url", json!("http://user:password@example.test/file.mp4")),
        ] {
            let mut excluded = direct.clone();
            excluded[field] = value;
            assert!(direct_stream(&excluded).is_none(), "{field}");
        }
    }

    #[test]
    fn adaptive_selection_keeps_separate_hls_and_dash_tracks() {
        let info = json!({"requested_downloads": [{"ext": "mp4", "requested_formats": [
            {"format_id": "video", "url": "https://cdn.test/video?id=1", "ext": "mp4",
             "protocol": "m3u8_native", "vcodec": "avc1", "acodec": "none"},
            {"format_id": "audio", "url": "https://cdn.test/manifest", "ext": "m4a",
             "protocol": "http_dash_segments", "vcodec": "none", "acodec": "mp4a",
             "fragment_base_url": "https://cdn.test/audio/",
             "fragments": [{"path": "init.mp4"}, {"url": "https://cdn.test/seg.m4s"}]}
        ]}]});
        assert!(super::super::adaptive::selection(&info, "mp4", false).is_some());
        let mut protected = info;
        protected["requested_downloads"][0]["requested_formats"][1]["has_drm"] = json!(true);
        assert!(super::super::adaptive::selection(&protected, "mp4", false).is_none());
    }

    #[tokio::test]
    async fn native_transfer_segments_media_and_rejects_a_web_page() {
        let files = tempfile::tempdir().unwrap();
        let output = tempfile::tempdir().unwrap();
        let mut media = vec![0; 2 << 20];
        media[..12].copy_from_slice(b"\0\0\0\x18ftypmp42");
        std::fs::write(files.path().join("real.mp4"), &media).unwrap();
        std::fs::write(files.path().join("login.mp4"), b"<html>Log in</html>").unwrap();
        let server = sdl_labserver::LabServer::start(sdl_labserver::Config {
            files: Some(files.path().to_owned()),
            ..Default::default()
        })
        .await
        .unwrap();
        let progress = Mutex::new(Progress {
            state: State::Running,
            downloaded: 0,
            total: None,
            speed: 0.0,
            events: Vec::new(),
            side_files: Vec::new(),
            sub_problems: Vec::new(),
            preview: None,
        });
        let failed = direct_stream(&stream(&server.url("/files/login.mp4"))).unwrap();
        assert!(
            !transfer(
                failed,
                output.path(),
                "chosen",
                Options::default(),
                &progress
            )
            .await
        );
        assert_eq!(std::fs::read_dir(output.path()).unwrap().count(), 0);
        let direct = direct_stream(&stream(&server.url("/files/real.mp4"))).unwrap();
        assert!(
            transfer(
                direct,
                output.path(),
                "chosen",
                Options::default(),
                &progress
            )
            .await
        );
        let dest = output.path().join("chosen.mp4");
        assert_eq!(
            progress.into_inner().unwrap().state,
            State::Done(dest.clone())
        );
        assert_eq!(std::fs::read(dest).unwrap(), media);
        tokio::time::timeout(Duration::from_secs(5), server.settled())
            .await
            .unwrap();
        assert!(
            server
                .log()
                .iter()
                .any(|entry| entry.path == "/files/real.mp4" && entry.status == 206)
        );
    }
}
