//! Capture a rolling HLS media playlist and remux the complete fragments on stop.

use std::fs::{self, OpenOptions};
use std::io;
use std::io::{BufRead, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::header::HeaderMap;
use sdl_engine::{Destination, Download, Options, Request, download, naming};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::watch;
use tokio::time::Instant;
use url::Url;

use super::{Progress, State, VideoJob, adaptive, look_up_cancellable, note, timestamp_ms};
use crate::proc::{self, FromBrowser, ProcError};
use crate::resolve::{
    LiveHls, LiveProtocol, dash_manifest_url, live_hls_format, live_protocol,
    recording_lookup_selector,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const MAX_PLAYLIST_BYTES: usize = 4 * 1024 * 1024;
// Map the first track of each kind present in the captured media.
const MEDIA_TRACKS: [(Option<bool>, Option<bool>, Option<&str>); 1] = [(None, None, None)];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingOptions {
    pub limit_ms: Option<u32>,
    pub refresh_ms: Option<u32>,
    pub initial_segments: Option<u32>,
}

impl RecordingOptions {
    /// A blank field uses the recorder's default. Zero initial segments waits for new media.
    pub fn parse(limit: &str, refresh: &str, initial: &str) -> Option<Self> {
        fn optional<T>(text: &str, parse: impl Fn(&str) -> Option<T>) -> Option<Option<T>> {
            let text = text.trim();
            if text.is_empty() {
                Some(None)
            } else {
                parse(text).map(Some)
            }
        }
        let positive_time = |s: &str| timestamp_ms(s).filter(|&ms| ms > 0);
        Some(Self {
            limit_ms: optional(limit, positive_time)?,
            refresh_ms: optional(refresh, positive_time)?,
            initial_segments: optional(initial, |s| s.parse().ok())?,
        })
    }
}

#[derive(Clone)]
pub(super) struct Control {
    stop: watch::Sender<bool>,
    started: Arc<Mutex<Option<Instant>>>,
}

impl Control {
    pub(super) fn stop(&self) {
        self.stop.send_replace(true);
    }

    pub(super) fn elapsed(&self) -> Option<Duration> {
        self.started.lock().unwrap().map(|start| start.elapsed())
    }

    async fn until_finished(&self, options: RecordingOptions) {
        let mut stop = self.stop.subscribe();
        let started = *self.started.lock().unwrap();
        let deadline = started
            .zip(options.limit_ms)
            .map(|(start, limit)| start + Duration::from_millis(u64::from(limit)));
        tokio::select! {
            _ = stop.wait_for(|stopped| *stopped) => {}
            _ = async {
                match deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => std::future::pending().await,
                }
            } => {}
        }
    }
}

struct Source {
    url: Url,
    headers: HeaderMap,
    tracks: LiveHls,
}

fn selected_formats(info: &Value) -> Option<(&Value, &[Value])> {
    if info["is_live"].as_bool() != Some(true) && info["live_status"].as_str() != Some("is_live") {
        return None;
    }
    let selected = match info.get("requested_downloads") {
        Some(Value::Array(formats)) if formats.len() == 1 => &formats[0],
        Some(Value::Null) | None => info,
        _ => return None,
    };
    let formats = selected
        .get("requested_formats")
        .filter(|formats| !formats.is_null())
        .unwrap_or(&info["requested_formats"]);
    match formats {
        Value::Array(formats) if formats.len() == 2 => Some((selected, formats)),
        Value::Null => Some((selected, std::slice::from_ref(selected))),
        _ => None,
    }
}

fn source(info: &Value) -> Option<Source> {
    let (_, formats) = selected_formats(info)?;
    let [format] = formats else {
        return None;
    };
    Some(Source {
        url: adaptive::http_url(Url::parse(format["url"].as_str()?).ok()?)?,
        headers: adaptive::media_headers([info, format])?,
        tracks: live_hls_format(
            format["protocol"].as_str(),
            format.get("has_drm"),
            format["vcodec"].as_str(),
            format["acodec"].as_str(),
            info["extractor_key"].as_str() == Some("Generic")
                && info["formats"]
                    .as_array()
                    .is_some_and(|formats| formats.len() == 1),
        )?,
    })
}

#[derive(Debug)]
struct UnsupportedPlaylist;

impl std::fmt::Display for UnsupportedPlaylist {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("This live HLS playlist requires FFmpeg's playlist reader")
    }
}

impl std::error::Error for UnsupportedPlaylist {}

#[derive(PartialEq, Eq)]
struct Input {
    url: Url,
    headers: HeaderMap,
    protocol: LiveProtocol,
}

fn ffmpeg_inputs(info: &Value) -> Option<(Vec<Input>, Vec<String>)> {
    let (selected, formats) = selected_formats(info)?;
    let mut inputs = Vec::new();
    let mut maps = Vec::new();
    for format in formats {
        let video = format["vcodec"].as_str();
        let audio = format["acodec"].as_str();
        let media_url = format["url"].as_str();
        let manifest = dash_manifest_url(format["manifest_url"].as_str(), media_url);
        let protocol = live_protocol(
            format["protocol"].as_str(),
            format.get("has_drm"),
            video,
            audio,
            true,
            manifest,
        )?;
        let url = if protocol == LiveProtocol::Dash {
            manifest
        } else {
            media_url
        }?;
        let input = Input {
            url: adaptive::http_url(Url::parse(url).ok()?)?,
            headers: adaptive::media_headers([info, selected, format])?,
            protocol,
        };
        let index = inputs
            .iter()
            .position(|other| other == &input)
            .unwrap_or(inputs.len());
        if index == inputs.len() {
            inputs.push(input);
        }
        for (kind, codec) in [('v', video), ('a', audio)] {
            if codec == Some("none") {
                continue;
            }
            let optional = if codec.is_none() { "?" } else { "" };
            let selector = if protocol == LiveProtocol::Dash {
                let id = format["format_id"]
                    .as_str()?
                    .replace('\\', "\\\\")
                    .replace(':', "\\:");
                format!("{index}:{kind}:m:id:{id}{optional}")
            } else {
                format!("{index}:{kind}:0{optional}")
            };
            maps.push(selector);
        }
    }
    (!maps.is_empty()).then_some((inputs, maps))
}

fn network_error() -> io::Error {
    io::Error::other("This live format is unavailable through the current network settings")
}

fn ffmpeg_proxy(options: &Options, inputs: &[Input]) -> Result<Option<Url>> {
    use sdl_engine::Proxy;
    let address = match &options.proxy {
        Proxy::None => return Ok(None),
        Proxy::System => {
            let first = sdl_engine::net::system_proxy(&inputs[0].url);
            if inputs
                .iter()
                .any(|input| sdl_engine::net::system_proxy(&input.url) != first)
            {
                return Err(network_error().into());
            }
            let Some(address) = first else {
                return Ok(None);
            };
            Url::parse(&address)?
        }
        Proxy::Manual {
            url,
            login,
            http: true,
            https: true,
        } => {
            let mut address = Url::parse(url)?;
            if let Some((user, password)) = login {
                address.set_username(user).map_err(|_| network_error())?;
                address
                    .set_password(Some(password))
                    .map_err(|_| network_error())?;
            }
            address
        }
        _ => return Err(network_error().into()),
    };
    if address.scheme() != "http" {
        return Err(network_error().into());
    }
    Ok(Some(address))
}

struct Playlist {
    sequence: u64,
    target: Duration,
    init: Option<Url>,
    segments: Vec<(Url, Duration)>,
    ended: bool,
}

impl Playlist {
    fn parse(base: &Url, text: &str) -> Option<Self> {
        let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
        if lines.next()? != "#EXTM3U" {
            return None;
        }
        let mut playlist = Self {
            sequence: 0,
            target: Duration::ZERO,
            init: None,
            segments: Vec::new(),
            ended: false,
        };
        let mut duration = None;
        for line in lines {
            let (tag, value) = line.split_once(':').unwrap_or((line, ""));
            match tag {
                "#EXT-X-TARGETDURATION" => {
                    playlist.target = Duration::from_secs(value.parse::<u32>().ok()?.into())
                }
                "#EXT-X-MEDIA-SEQUENCE" if playlist.segments.is_empty() && duration.is_none() => {
                    playlist.sequence = value.parse().ok()?;
                }
                "#EXT-X-ENDLIST" if duration.is_none() => playlist.ended = true,
                "#EXTINF" if duration.is_none() && !playlist.ended => {
                    let seconds = value.split(',').next()?.parse::<f64>().ok()?;
                    duration = Some(Duration::try_from_secs_f64(seconds).ok()?);
                }
                "#EXT-X-MAP" if playlist.segments.is_empty() && playlist.init.is_none() => {
                    let uri = value.strip_prefix("URI=\"")?.strip_suffix('"')?;
                    if uri.contains('"') {
                        return None;
                    }
                    playlist.init = Some(adaptive::http_url(base.join(uri).ok()?)?);
                }
                "#EXT-X-KEY" if value == "METHOD=NONE" => {}
                "#EXT-X-VERSION"
                | "#EXT-X-PLAYLIST-TYPE"
                | "#EXT-X-INDEPENDENT-SEGMENTS"
                | "#EXT-X-PROGRAM-DATE-TIME"
                | "#EXT-X-SPLICEPOINT-SCTE35"
                | "#EXT-X-DISCONTINUITY-SEQUENCE" => {}
                _ if line.starts_with("#EXT") => return None,
                _ if line.starts_with('#') => {}
                _ => playlist
                    .segments
                    .push((adaptive::http_url(base.join(line).ok()?)?, duration.take()?)),
            }
        }
        playlist
            .sequence
            .checked_add(playlist.segments.len() as u64)?;
        (!playlist.target.is_zero() && duration.is_none()).then_some(playlist)
    }

    fn start(&self, initial: Option<u32>) -> u64 {
        let count = match initial {
            Some(count) => count as usize,
            None => {
                let mut duration = Duration::ZERO;
                self.segments
                    .iter()
                    .rev()
                    .take_while(|(_, length)| {
                        let include = duration < self.target * 3;
                        duration = duration.saturating_add(*length);
                        include
                    })
                    .count()
            }
        };
        self.sequence + self.segments.len().saturating_sub(count) as u64
    }
}

async fn playlist(source: &Source, options: &Options) -> Result<Playlist> {
    let client = download::http_client(options, &source.url)?;
    let mut response = client
        .get(source.url.clone())
        .headers(source.headers.clone())
        .timeout(options.connect_timeout.saturating_add(options.read_timeout))
        .send()
        .await?
        .error_for_status()?;
    let url = response.url().clone();
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if chunk.len() > MAX_PLAYLIST_BYTES.saturating_sub(bytes.len()) {
            return Err(io::Error::other("Live playlist is too large").into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Playlist::parse(&url, std::str::from_utf8(&bytes)?).ok_or_else(|| UnsupportedPlaylist.into())
}

struct Recording<'a> {
    cache: &'a Path,
    options: Options,
    on_file_created: Option<download::FileHook>,
    settings: RecordingOptions,
    progress: &'a Mutex<Progress>,
    control: &'a Control,
}

impl Recording<'_> {
    fn capture_ffmpeg(&self, info: &Value, ffmpeg: &Path) -> Result<()> {
        let (inputs, maps) = ffmpeg_inputs(info).ok_or_else(|| {
            io::Error::other("The selected format is no longer a supported live stream")
        })?;
        let mut proxy = ffmpeg_proxy(&self.options, &inputs)?;
        let route = self.options.route.clone();
        let dns = self.options.dns.clone();
        let relay = if !matches!(route, sdl_engine::Route::Any) || !dns.is_system() {
            if proxy.is_some() || matches!(route, sdl_engine::Route::Down { .. }) {
                return Err(network_error().into());
            }
            Some(crate::relay::Relay::start(Arc::new(move || {
                (route.clone(), dns.clone())
            }))?)
        } else {
            None
        };
        if let Some(relay) = &relay {
            proxy = Some(Url::parse(&relay.url())?);
        }

        let path = self.cache.join("capture.mkv");
        let timeout = self
            .options
            .read_timeout
            .clamp(Duration::from_secs(1), Duration::from_secs(10));
        let mut cmd = Command::new(ffmpeg);
        cmd.stdin(Stdio::piped()).args([
            "-v",
            "error",
            "-nostats",
            "-stats_period",
            "0.25",
            "-progress",
            "pipe:1",
            "-abort_on",
            "empty_output+empty_output_stream",
            "-y",
        ]);
        for name in ["http_proxy", "https_proxy", "all_proxy", "no_proxy"] {
            cmd.env_remove(name).env_remove(name.to_ascii_uppercase());
        }
        if let Some(proxy) = &proxy {
            cmd.env("http_proxy", proxy.as_str());
        }
        for (index, input) in inputs.iter().enumerate() {
            let mut headers = String::new();
            for (name, value) in &input.headers {
                headers.push_str(&format!("{name}: {}\r\n", value.to_str()?));
            }
            if !input.headers.contains_key("user-agent") {
                let agent = reqwest::header::HeaderValue::from_str(&self.options.user_agent)?;
                headers.push_str(&format!("User-Agent: {}\r\n", agent.to_str()?));
            }
            cmd.args(["-protocol_whitelist", "http,https,tls,tcp,httpproxy,crypto"])
                .args(["-rw_timeout", &timeout.as_micros().to_string()])
                .args(["-headers", &headers]);
            if input.url.scheme() == "https" {
                cmd.args(["-tls_verify", "1"]);
            }
            match input.protocol {
                LiveProtocol::Hls => {
                    cmd.args(["-f", "hls"]);
                    if index > 0 && inputs[0].protocol == LiveProtocol::Hls {
                        cmd.args(["-isync", "0"]);
                    }
                }
                LiveProtocol::Dash => {
                    cmd.args(["-f", "dash"]);
                }
                LiveProtocol::Http => {
                    cmd.args([
                        "-format_whitelist",
                        "mov,matroska,webm,mpegts,aac,mp3,ogg,flac,wav,flv",
                    ]);
                }
            }
            cmd.args(["-i", input.url.as_str()]);
        }
        for map in &maps {
            cmd.args(["-map", map]);
        }
        cmd.args([
            "-sn",
            "-dn",
            "-c",
            "copy",
            "-cluster_time_limit",
            "500",
            "-flush_packets",
            "1",
        ])
        .arg(&path);
        if *self.control.stop.borrow() {
            return Ok(());
        }
        let mut capture = proc::spawn_with_stdin(cmd, "ffmpeg")?;
        let stdout = capture
            .child
            .stdout
            .take()
            .expect("the helper's stdout is piped");
        let (ticks, reports) = std::sync::mpsc::channel();
        let progress_reader = std::thread::spawn(move || {
            let mut started = false;
            let mut bytes = 0;
            for line in io::BufReader::new(stdout)
                .lines()
                .map_while(std::result::Result::ok)
            {
                if let Some(time) = line.strip_prefix("out_time_us=") {
                    started |= time.parse::<i64>().is_ok_and(|time| time > 0);
                } else if let Some(size) = line.strip_prefix("total_size=") {
                    bytes = size.parse().unwrap_or(bytes);
                } else if line.starts_with("progress=") && ticks.send((started, bytes)).is_err() {
                    break;
                }
            }
        });
        let mut stop_at = None;
        let mut previous = (Instant::now(), 0_u64);
        let mut update_progress = || {
            for (started, bytes) in reports.try_iter() {
                if started {
                    self.control
                        .started
                        .lock()
                        .unwrap()
                        .get_or_insert_with(Instant::now);
                }
                let mut progress = self.progress.lock().unwrap();
                progress.downloaded = bytes;
                progress.speed = bytes.saturating_sub(previous.1) as f64
                    / previous.0.elapsed().as_secs_f64().max(0.001);
                previous = (Instant::now(), bytes);
            }
        };
        let status = loop {
            update_progress();
            if let Some(status) = capture.child.try_wait()? {
                break status;
            }
            let elapsed = self.control.elapsed();
            let limit_reached = elapsed
                .zip(self.settings.limit_ms)
                .is_some_and(|(elapsed, ms)| elapsed >= Duration::from_millis(u64::from(ms)));
            if stop_at.is_none() && (*self.control.stop.borrow() || limit_reached) {
                if let Some(mut stdin) = capture.child.stdin.take() {
                    let _ = stdin.write_all(b"q\n");
                }
                stop_at = Some(Instant::now());
            }
            if stop_at.is_some_and(|stop_at| stop_at.elapsed() >= timeout) {
                capture.kill();
                break capture.child.wait()?;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let _ = progress_reader.join();
        update_progress();
        if !status.success() && self.control.elapsed().is_none() {
            let _ = fs::remove_file(&path);
        }
        if status.success() || stop_at.is_some() {
            Ok(())
        } else {
            // FFmpeg errors can print signed URLs or credentials.
            Err(io::Error::other("FFmpeg could not finish reading the live stream").into())
        }
    }

    async fn fetch(
        &self,
        source: &Source,
        url: &Url,
        dest: &Path,
        check_tracks: Option<&Path>,
    ) -> Result<Option<u64>> {
        // Commit only complete fragments. A canceled in-flight transfer lives in its own folder.
        let scratch = tempfile::tempdir_in(self.cache)?;
        let file = scratch.path().join("fragment.media");
        let dl = Download::start(
            Request {
                url: url.clone(),
                headers: source.headers.clone(),
                dest: Destination::File(file.clone()),
            },
            self.options.clone(),
        );
        tokio::select! {
            () = async {
                while !matches!(dl.snapshot().state, download::State::Done | download::State::Failed | download::State::Cancelled) {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            } => {}
            () = self.control.until_finished(self.settings) => {
                dl.cancel();
                let _ = dl.wait().await;
                return Ok(None);
            }
        }
        let result = dl.wait().await?;
        if result.path != file || !adaptive::fragment_header(&file)? {
            return Err(io::Error::other("Unexpected live media fragment").into());
        }
        if let Some(ffmpeg) = check_tracks
            && !self.check_tracks(ffmpeg, &file).await?
        {
            return Ok(None);
        }
        fs::rename(file, dest)?;
        Ok(Some(result.size))
    }

    async fn check_tracks(&self, ffmpeg: &Path, fragment: &Path) -> Result<bool> {
        let init = self.cache.join("init.media");
        let input = self.assemble(
            init.exists()
                .then_some(init.as_path())
                .into_iter()
                .chain([fragment]),
        )?;
        let output = tempfile::Builder::new()
            .suffix(".mkv")
            .tempfile_in(self.cache)?;
        let stopping = || *self.control.stop.borrow();
        let deadline = Instant::now() + Duration::from_secs(15);
        let checked = adaptive::remux(
            ffmpeg,
            &[input.path().to_owned()],
            MEDIA_TRACKS,
            output.path(),
            || stopping() || Instant::now() >= deadline,
        )
        .await;
        if stopping() {
            return Ok(false);
        }
        checked.map_err(|error| {
            io::Error::other(format!(
                "Could not verify playable video or audio in the first HLS segment. {error}"
            ))
        })?;
        Ok(true)
    }

    fn assemble(
        &self,
        fragments: impl IntoIterator<Item = impl AsRef<Path>>,
    ) -> io::Result<tempfile::NamedTempFile> {
        let mut input = tempfile::NamedTempFile::new_in(self.cache)?;
        for fragment in fragments {
            io::copy(&mut fs::File::open(fragment)?, input.as_file_mut())?;
        }
        Ok(input)
    }

    async fn capture(&self, source: &Source, ffmpeg: &Path) -> Result<()> {
        let mut next = None;
        let mut previous_window = None;
        let mut init = None;
        let mut playlist_failures = 0;
        let mut fragment_failures = 0;
        let mut downloaded = 0_u64;
        let mut retry_after = Duration::from_secs(1);
        loop {
            let requested = Instant::now();
            let window = tokio::select! {
                biased;
                () = self.control.until_finished(self.settings) => break,
                result = playlist(source, &self.options) => match result {
                    Ok(window) => window,
                    Err(error) if error.is::<reqwest::Error>() && playlist_failures < 2 => {
                        playlist_failures += 1;
                        tokio::select! {
                            () = self.control.until_finished(self.settings) => break,
                            () = tokio::time::sleep_until(requested + retry_after) => continue,
                        }
                    }
                    Err(error) => return Err(error),
                },
            };
            playlist_failures = 0;
            if let Some(previous) = &init {
                if previous != &window.init {
                    return Err(io::Error::other("The live initialization segment changed").into());
                }
            } else {
                if let Some(url) = &window.init
                    && self
                        .fetch(source, url, &self.cache.join("init.media"), None)
                        .await?
                        .is_none()
                {
                    break;
                }
                init = Some(window.init.clone());
            }
            let mut seq = next.unwrap_or_else(|| window.start(self.settings.initial_segments));
            if seq < window.sequence {
                note(
                    self.progress,
                    format!(
                        "{} live segments expired before capture",
                        window.sequence - seq
                    ),
                );
                seq = window.sequence;
                fragment_failures = 0;
            }
            next = Some(seq);
            let mut retry_fragment = false;
            for (index, (url, _)) in window.segments.iter().enumerate() {
                let sequence = window.sequence + index as u64;
                if sequence < seq {
                    continue;
                }
                let before = Instant::now();
                let check_tracks = (downloaded == 0 && source.tracks == LiveHls::NeedsTrackCheck)
                    .then_some(ffmpeg);
                match self
                    .fetch(
                        source,
                        url,
                        &self.cache.join(format!("{sequence:020}.media")),
                        check_tracks,
                    )
                    .await
                {
                    Ok(Some(size)) => {
                        self.control
                            .started
                            .lock()
                            .unwrap()
                            .get_or_insert_with(Instant::now);
                        downloaded = downloaded.saturating_add(size);
                        let mut p = self.progress.lock().unwrap();
                        p.downloaded = downloaded;
                        p.speed = size as f64 / before.elapsed().as_secs_f64().max(0.001);
                        next = Some(sequence + 1);
                        fragment_failures = 0;
                    }
                    Ok(None) => return Ok(()),
                    Err(error) if error.is::<download::Error>() && fragment_failures < 2 => {
                        fragment_failures += 1;
                        retry_fragment = true;
                        break;
                    }
                    Err(error) => return Err(error),
                }
            }
            if window.ended && !retry_fragment {
                break;
            }
            let identity = (window.sequence, window.segments.len());
            let minimum = if previous_window == Some(identity) {
                window.target / 2
            } else {
                window.target
            };
            previous_window = Some(identity);
            let refresh = Duration::from_millis(u64::from(self.settings.refresh_ms.unwrap_or(0)));
            retry_after = minimum.max(refresh);
            tokio::select! {
                () = self.control.until_finished(self.settings) => break,
                () = tokio::time::sleep_until(requested + retry_after) => {}
            }
        }
        Ok(())
    }

    async fn save(&self, ffmpeg: &Path, dir: &Path, stem: &str) -> Result<bool> {
        let capture = self.cache.join("capture.mkv");
        let mut fragments = Vec::new();
        for entry in fs::read_dir(self.cache)? {
            let path = entry?.path();
            let sequence = path
                .file_stem()
                .and_then(|name| name.to_str())
                .filter(|name| name.len() == 20)
                .and_then(|name| name.parse::<u64>().ok());
            if sequence.is_some() && path.extension().is_some_and(|ext| ext == "media") {
                fragments.push(path);
            }
        }
        let segmented = !fragments.is_empty();
        if !segmented && !capture.is_file() {
            return Ok(false);
        }
        fragments.sort_unstable();
        let init = self.cache.join("init.media");
        if segmented && init.exists() {
            fragments.insert(0, init);
        }
        {
            let mut p = self.progress.lock().unwrap();
            p.state = State::Finalizing;
            p.speed = 0.0;
        }
        let input = segmented.then(|| self.assemble(fragments)).transpose()?;
        let input_path = input
            .as_ref()
            .map_or(capture.as_path(), tempfile::NamedTempFile::path);
        let output = tempfile::Builder::new()
            .suffix(".mkv")
            .tempfile_in(self.cache)?
            .into_temp_path();
        adaptive::remux(
            ffmpeg,
            &[input_path.to_owned()],
            MEDIA_TRACKS,
            &output,
            || false,
        )
        .await
        .map_err(|error| io::Error::other(format!(
            "Could not finalize the live recording. Captured segments were kept. Resume to retry saving. {error}"
        )))?;
        if let Some(hook) = &self.on_file_created {
            (hook.0)(&output);
        }
        let size = fs::metadata(&output)?.len();
        let dest = naming::unique_path(dir, &naming::sanitize(&format!("{stem}.mkv")));
        output.persist_noclobber(&dest)?;
        let mut p = self.progress.lock().unwrap();
        p.downloaded = size;
        p.total = Some(size);
        p.state = State::Done(dest);
        Ok(true)
    }
}

fn open_lock(cache: &Path) -> io::Result<fs::File> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(cache.with_extension("recording-lock"))
}

impl VideoJob {
    pub fn discard_recording(dest: &Path, url: &str, selector: &str) {
        let Some((dir, stem)) = dest.parent().zip(dest.file_stem().and_then(|s| s.to_str())) else {
            return;
        };
        let cache = adaptive::cache_path(dir, stem, url, selector).with_extension("recording");
        if cache.is_dir()
            && let Ok(lock) = open_lock(&cache)
            && lock.try_lock().is_ok()
        {
            let _ = fs::remove_dir_all(cache);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start_recording(
        exe: &Path,
        ffmpeg: &Path,
        url: &str,
        selector: &str,
        dir: &Path,
        stem: &str,
        browser: &FromBrowser,
        settings: RecordingOptions,
        rt: tokio::runtime::Handle,
        mut options: Options,
    ) -> std::result::Result<Self, ProcError> {
        proc::safe(url)?;
        proc::safe(selector)?;
        let (args, cookies) = browser.args(url)?;
        let cache = adaptive::cache_path(dir, stem, url, selector).with_extension("recording");
        let (stop, _) = watch::channel(false);
        let control = Control {
            stop,
            started: Arc::new(Mutex::new(None)),
        };
        let progress = Arc::new(Mutex::new(Progress {
            state: State::Running,
            downloaded: 0,
            total: None,
            speed: 0.0,
            events: Vec::new(),
            side_files: Vec::new(),
            sub_problems: Vec::new(),
            preview: None,
        }));
        let (exe, ffmpeg, url, selector, dir, stem) = (
            exe.to_owned(),
            ffmpeg.to_owned(),
            url.to_owned(),
            selector.to_owned(),
            dir.to_owned(),
            stem.to_owned(),
        );
        options.mirrors.clear();
        options.unlocker = None;
        options.checksum = None;
        options.max_retries = options.max_retries.min(1);
        let on_file_created = options.on_file_created.take();
        options.max_connections = 1;
        let (work_progress, work_control) = (progress.clone(), control.clone());
        std::thread::spawn(move || {
            let _cookies = cookies;
            let recording = Recording {
                cache: &cache,
                options,
                on_file_created,
                settings,
                progress: &work_progress,
                control: &work_control,
            };
            let run = || -> Result<()> {
                fs::create_dir_all(&cache)?;
                let lock = open_lock(&cache)?;
                lock.try_lock()?;
                if rt.block_on(recording.save(&ffmpeg, &dir, &stem))? {
                    let _ = fs::remove_dir_all(&cache);
                    return Ok(());
                }
                // Clear a stale initialization fragment from a session that captured no media.
                match fs::remove_file(cache.join("init.media")) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
                let capture = (|| -> Result<()> {
                    let stopping = || *work_control.stop.borrow();
                    if stopping() {
                        return Ok(());
                    }
                    let (info, _) = look_up_cancellable(
                        &exe,
                        &url,
                        &args,
                        Some(recording_lookup_selector(&selector)),
                        stopping,
                    )
                    .map_err(io::Error::other)?;
                    if let Some(source) = source(&info) {
                        match rt.block_on(recording.capture(&source, &ffmpeg)) {
                            Err(error)
                                if error.is::<UnsupportedPlaylist>()
                                    && !stopping()
                                    && work_control.elapsed().is_none()
                                    && settings.refresh_ms.is_none()
                                    && settings.initial_segments.is_none() => {}
                            result => return result,
                        }
                    }
                    recording.capture_ffmpeg(&info, &ffmpeg)
                })();
                if let Err(error) = &capture
                    && !*work_control.stop.borrow()
                {
                    // Network error messages may include signed playlist or fragment URLs.
                    if error.is::<reqwest::Error>() || error.is::<download::Error>() {
                        note(
                            &work_progress,
                            "The live connection failed. Saving any captured segments.".into(),
                        );
                    } else {
                        note(&work_progress, error.to_string());
                    }
                }
                if rt.block_on(recording.save(&ffmpeg, &dir, &stem))? {
                    let _ = fs::remove_dir_all(&cache);
                    return Ok(());
                }
                let _ = fs::remove_dir_all(&cache);
                if *work_control.stop.borrow() {
                    work_progress.lock().unwrap().state = State::Stopped;
                    return Ok(());
                }
                capture.map_err(|error| {
                    if error.is::<reqwest::Error>() || error.is::<download::Error>() {
                        io::Error::other(
                            "The live connection failed before any segments were captured",
                        )
                        .into()
                    } else {
                        error
                    }
                })?;
                Err(
                    io::Error::other("The live stream ended before any segments were captured")
                        .into(),
                )
            };
            let failure = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)) {
                Ok(Ok(())) => None,
                Ok(Err(error)) => Some(error.to_string()),
                Err(_) => Some("Live recording stopped on an internal error".into()),
            };
            if let Some(error) = failure {
                let mut p = work_progress
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                p.speed = 0.0;
                p.state = State::Failed(error);
            }
        });
        Ok(Self {
            child: Arc::new(Mutex::new(None)),
            progress,
            recording: Some(control),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires SDL_LIVE_YTDLP and SDL_LIVE_FFMPEG with libx264 and AAC encoders"]
    async fn ffmpeg_records_split_hls_dash_and_http() {
        let ffmpeg = std::path::PathBuf::from(std::env::var_os("SDL_LIVE_FFMPEG").unwrap());
        let files = tempfile::tempdir().unwrap();
        let generate = |args: &[&str]| {
            let result = Command::new(&ffmpeg)
                .current_dir(files.path())
                .args(["-v", "error"])
                .args(args)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
        };
        generate(&[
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
            "source.mp4",
        ]);
        generate(&[
            "-i",
            "source.mp4",
            "-c",
            "copy",
            "-f",
            "mpegts",
            "source.ts",
        ]);
        generate(&[
            "-i",
            "source.mp4",
            "-an",
            "-c",
            "copy",
            "-f",
            "hls",
            "-hls_time",
            "1",
            "video.m3u8",
        ]);
        generate(&[
            "-i",
            "source.mp4",
            "-vn",
            "-c",
            "copy",
            "-f",
            "hls",
            "-hls_time",
            "1",
            "audio.m3u8",
        ]);
        generate(&[
            "-i",
            "source.mp4",
            "-c",
            "copy",
            "-f",
            "dash",
            "-seg_duration",
            "1",
            "test.mpd",
        ]);
        generate(&[
            "-i",
            "source.mp4",
            "-c",
            "copy",
            "-f",
            "hls",
            "-hls_time",
            "1",
            "-hls_flags",
            "single_file",
            "range.m3u8",
        ]);

        let server = sdl_labserver::LabServer::start(sdl_labserver::Config {
            files: Some(files.path().to_owned()),
            ..Default::default()
        })
        .await
        .unwrap();
        let track = |id, protocol, file, video, audio| {
            serde_json::json!({
                "format_id": id, "protocol": protocol, "url": server.url(&format!("/files/{file}")),
                "vcodec": video, "acodec": audio,
            })
        };
        let cases = [
            (
                "split HLS",
                serde_json::json!({"is_live": true, "requested_formats": [
                    track("v", "m3u8_native", "video.m3u8", "avc1", "none"),
                    track("a", "m3u8_native", "audio.m3u8", "none", "aac"),
                ]}),
            ),
            (
                "DASH",
                serde_json::json!({"is_live": true, "requested_downloads": [{"requested_formats": [
                    track("0", "http_dash_segments", "test.mpd", "avc1", "none"),
                    track("1", "http_dash_segments", "test.mpd", "none", "aac"),
                ]}]}),
            ),
            ("HTTP", {
                let mut info = track("direct", "http", "source.ts", "avc1", "aac");
                info["is_live"] = true.into();
                info
            }),
            ("HLS byte ranges", {
                let mut info = track("range", "m3u8_native", "range.m3u8", "avc1", "aac");
                info["is_live"] = true.into();
                let url = Url::parse(info["url"].as_str().unwrap()).unwrap();
                let playlist = fs::read_to_string(files.path().join("range.m3u8")).unwrap();
                assert!(Playlist::parse(&url, &playlist).is_none());
                info
            }),
        ];
        for (name, info) in cases {
            let cache = tempfile::tempdir().unwrap();
            let output = tempfile::tempdir().unwrap();
            let (stop, _) = watch::channel(false);
            let control = Control {
                stop,
                started: Arc::new(Mutex::new(None)),
            };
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
            let recording = Recording {
                cache: cache.path(),
                options: Options::default(),
                on_file_created: None,
                settings: RecordingOptions::default(),
                progress: &progress,
                control: &control,
            };
            recording
                .capture_ffmpeg(&info, &ffmpeg)
                .unwrap_or_else(|error| panic!("{name}: {error}"));
            assert!(
                recording
                    .save(&ffmpeg, output.path(), "live")
                    .await
                    .unwrap()
            );
            let decoded = Command::new(&ffmpeg)
                .args(["-v", "error", "-xerror", "-i"])
                .arg(output.path().join("live.mkv"))
                .args(["-map", "0:v:0", "-map", "0:a:0", "-f", "null", "-"])
                .output()
                .unwrap();
            assert!(
                decoded.status.success(),
                "{name}: {}",
                String::from_utf8_lossy(&decoded.stderr)
            );
        }

        let ytdlp = std::path::PathBuf::from(std::env::var_os("SDL_LIVE_YTDLP").unwrap());
        let mut generator = Command::new(&ffmpeg);
        generator.current_dir(files.path()).args([
            "-v",
            "error",
            "-re",
            "-stream_loop",
            "-1",
            "-i",
            "source.mp4",
            "-t",
            "25",
            "-c",
            "copy",
            "-f",
            "dash",
            "-seg_duration",
            "1",
            "-window_size",
            "5",
            "-init_seg_name",
            "live-init-$RepresentationID$.m4s",
            "-media_seg_name",
            "live-segment-$RepresentationID$-$Number$.m4s",
            "dynamic.mpd",
        ]);
        let mut generator = proc::spawn(generator, "ffmpeg fixture").unwrap();
        let manifest = files.path().join("dynamic.mpd");
        tokio::time::timeout(Duration::from_secs(10), async {
            while !fs::read_to_string(&manifest).is_ok_and(|mpd| mpd.contains("type=\"dynamic\"")) {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .unwrap();

        let page = server.url("/files/dynamic.mpd");
        let browser = FromBrowser::default();
        let video = crate::resolve::resolve(&ytdlp, &page, &browser).unwrap();
        assert!(video.live);
        let choices = crate::resolve::recording_choices(&video);
        assert_eq!(choices[0].selector, "live-ffmpeg:0+1");
        let output = tempfile::tempdir().unwrap();
        let recording = VideoJob::start_recording(
            &ytdlp,
            &ffmpeg,
            &page,
            &choices[0].selector,
            output.path(),
            "dynamic",
            &browser,
            RecordingOptions {
                limit_ms: Some(750),
                ..Default::default()
            },
            tokio::runtime::Handle::current(),
            Options::default(),
        )
        .unwrap();
        let state = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let state = recording.progress().state;
                if !matches!(state, State::Running | State::Finalizing) {
                    break state;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await;
        generator.kill();
        let _ = generator.child.wait();
        let saved = output.path().join("dynamic.mkv");
        assert_eq!(state.unwrap(), State::Done(saved.clone()));
        assert!(recording.recording_elapsed().unwrap() >= Duration::from_millis(750));
        let decoded = Command::new(&ffmpeg)
            .args(["-v", "error", "-xerror", "-i"])
            .arg(saved)
            .args(["-map", "0:v:0", "-map", "0:a:0", "-f", "null", "-"])
            .output()
            .unwrap();
        assert!(
            decoded.status.success(),
            "{}",
            String::from_utf8_lossy(&decoded.stderr)
        );
    }

    #[test]
    fn recording_options_and_live_window() {
        assert_eq!(
            RecordingOptions::parse("30:00", "2.5", "0"),
            Some(RecordingOptions {
                limit_ms: Some(1_800_000),
                refresh_ms: Some(2500),
                initial_segments: Some(0)
            })
        );
        assert_eq!(RecordingOptions::parse("0", "", ""), None);
        assert_eq!(RecordingOptions::parse("", "x", ""), None);
        assert_eq!(RecordingOptions::parse("", "", "-3"), None);
        let url = Url::parse("https://example.com/hls/live.m3u8").unwrap();
        let manifest = "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:17\n#EXTINF:2,\na.ts\n#EXTINF:2,\nb.ts\n#EXTINF:2,\nc.ts\n#EXTINF:2,\nd.ts\n";
        let window = Playlist::parse(&url, manifest).unwrap();
        assert_eq!(window.start(None), 18);
        assert_eq!(window.start(Some(2)), 19);
        assert_eq!(window.start(Some(0)), 21);
        assert_eq!(window.segments[0].0.path(), "/hls/a.ts");
        let with_splice_marker = manifest.replace(
            "#EXTINF:2,\nc.ts",
            "#EXT-X-SPLICEPOINT-SCTE35:/DAA\n#EXTINF:2,\nc.ts",
        );
        let marked = Playlist::parse(&url, &with_splice_marker).unwrap();
        assert_eq!(marked.segments, window.segments);
        for tag in [
            "#EXT-X-KEY:METHOD=AES-128,URI=\"key\"",
            "#EXT-X-BYTERANGE:500",
            "#EXT-X-DISCONTINUITY",
        ] {
            assert!(Playlist::parse(&url, &format!("{manifest}{tag}\n")).is_none());
        }
    }

    fn write_window(dir: &Path, sequence: u64, files: &[&str], ended: bool) {
        let mut file = tempfile::NamedTempFile::new_in(dir).unwrap();
        writeln!(
            file,
            "#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXT-X-MEDIA-SEQUENCE:{sequence}"
        )
        .unwrap();
        for path in files {
            writeln!(file, "#EXTINF:1,\n{path}").unwrap();
        }
        if ended {
            writeln!(file, "#EXT-X-ENDLIST").unwrap();
        }
        file.persist(dir.join("live.m3u8")).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires SDL_LIVE_YTDLP and SDL_LIVE_FFMPEG with MPEG-2 video, AAC and libx264 encoders"]
    async fn live_recording_saves_playable_video_on_stop_limit_and_stream_end() {
        let ffmpeg = std::path::PathBuf::from(std::env::var_os("SDL_LIVE_FFMPEG").unwrap());
        let ytdlp = std::path::PathBuf::from(std::env::var_os("SDL_LIVE_YTDLP").unwrap());
        let files = tempfile::tempdir().unwrap();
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
                "mpeg2video",
                "-g",
                "10",
                "-c:a",
                "aac",
                "-f",
                "hls",
                "-hls_time",
                "1",
                "-hls_segment_filename",
                "sample%d.ts",
                "source.m3u8",
            ])
            .status()
            .unwrap();
        assert!(generated.success());
        let server = sdl_labserver::LabServer::start(sdl_labserver::Config {
            files: Some(files.path().to_owned()),
            ..Default::default()
        })
        .await
        .unwrap();
        let info = serde_json::json!({
            "is_live": true, "format_id": "test", "protocol": "m3u8_native",
            "vcodec": "avc1", "acodec": "aac", "url": server.url("/files/live.m3u8")
        });
        let source = source(&info).unwrap();
        for mode in ["stop", "limit", "end"] {
            write_window(files.path(), 11, &["sample0.ts"], false);
            let output = tempfile::tempdir().unwrap();
            let cache = tempfile::tempdir().unwrap();
            let (stop, _) = watch::channel(false);
            let control = Control {
                stop,
                started: Arc::new(Mutex::new(None)),
            };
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
            let recording = Recording {
                cache: cache.path(),
                options: Options::default(),
                on_file_created: None,
                settings: RecordingOptions {
                    limit_ms: (mode == "limit").then_some(250),
                    ..Default::default()
                },
                progress: &progress,
                control: &control,
            };
            let cache_dir = cache.path();
            let wait_for_fragment = |name: &'static str| async move {
                while !cache_dir.join(name).exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            let change_window = async {
                wait_for_fragment("00000000000000000011.media").await;
                match mode {
                    "stop" => control.stop(),
                    "end" => {
                        write_window(files.path(), 11, &["sample0.ts", "sample1.ts"], false);
                        wait_for_fragment("00000000000000000012.media").await;
                        write_window(files.path(), 14, &["sample2.ts"], true);
                    }
                    _ => {}
                }
            };
            let (capture, ()) = tokio::time::timeout(Duration::from_secs(12), async {
                tokio::join!(recording.capture(&source, &ffmpeg), change_window)
            })
            .await
            .unwrap();
            capture.unwrap();
            let snapshot = progress.lock().unwrap().clone();
            let bytes = |file: &str| fs::metadata(files.path().join(file)).unwrap().len();
            let expected = if mode == "end" {
                assert!(
                    snapshot
                        .events
                        .iter()
                        .any(|(_, text)| text == "1 live segments expired before capture")
                );
                bytes("sample0.ts") + bytes("sample1.ts") + bytes("sample2.ts")
            } else {
                bytes("sample0.ts")
            };
            assert_eq!(snapshot.downloaded, expected, "{mode}");
            if mode == "limit" {
                assert!(control.elapsed().unwrap() >= Duration::from_millis(250));
            }

            // Retry finalization using the saved fragments after a missing helper.
            if mode == "stop" {
                assert!(
                    recording
                        .save(&output.path().join("missing-ffmpeg"), output.path(), mode)
                        .await
                        .is_err()
                );
                assert!(cache.path().join("00000000000000000011.media").exists());
            }
            assert!(recording.save(&ffmpeg, output.path(), mode).await.unwrap());
            let State::Done(path) = progress.lock().unwrap().state.clone() else {
                panic!("{mode} was not saved")
            };
            let decoded = Command::new(&ffmpeg)
                .args(["-v", "error", "-xerror", "-i"])
                .arg(path)
                .args(["-map", "0:v:0", "-map", "0:a:0", "-f", "null", "-"])
                .status()
                .unwrap();
            assert!(decoded.success(), "{mode}");
        }

        write_window(files.path(), 11, &["sample0.ts"], false);
        fs::write(files.path().join("master.m3u8"), concat!(
            "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=150000,CODECS=\"mp4v.61,mp4a.40.2\",RESOLUTION=128x96\n",
            "live.m3u8\n",
        )).unwrap();
        assert!(
            Command::new(&ffmpeg)
                .current_dir(files.path())
                .args([
                    "-v",
                    "error",
                    "-i",
                    "sample0.ts",
                    "-map",
                    "0:a:0",
                    "-c",
                    "copy",
                    "-f",
                    "mpegts",
                    "audio.ts"
                ])
                .status()
                .unwrap()
                .success()
        );
        write_window(files.path(), 11, &["audio.ts"], false);
        fs::rename(
            files.path().join("live.m3u8"),
            files.path().join("audio.m3u8"),
        )
        .unwrap();
        write_window(files.path(), 11, &["sample0.ts"], false);
        assert!(
            Command::new(&ffmpeg)
                .current_dir(files.path())
                .args([
                    "-v",
                    "error",
                    "-i",
                    "sample0.ts",
                    "-an",
                    "-c:v",
                    "libx264",
                    "-f",
                    "hls",
                    "-hls_segment_type",
                    "fmp4",
                    "-hls_flags",
                    "omit_endlist",
                    "video.m3u8",
                ])
                .status()
                .unwrap()
                .success()
        );
        for (manifest, video_track, audio_track) in [
            ("master.m3u8", true, true),
            ("live.m3u8", true, true),
            ("audio.m3u8", false, true),
            ("video.m3u8", true, false),
        ] {
            let page = server.url(&format!("/files/{manifest}"));
            let browser = FromBrowser::default();
            let video = crate::resolve::resolve(&ytdlp, &page, &browser).unwrap();
            assert!(video.live);
            let choices = crate::resolve::recording_choices(&video);
            assert_eq!(choices.len(), 1);
            let output = tempfile::tempdir().unwrap();
            let job = VideoJob::start_recording(
                &ytdlp,
                &ffmpeg,
                &page,
                &choices[0].selector,
                output.path(),
                "live",
                &browser,
                RecordingOptions {
                    limit_ms: Some(250),
                    ..Default::default()
                },
                tokio::runtime::Handle::current(),
                Options::default(),
            )
            .unwrap();
            let final_state = tokio::time::timeout(Duration::from_secs(20), async {
                loop {
                    let state = job.progress().state;
                    if !matches!(state, State::Running | State::Finalizing) {
                        break state;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
            .await
            .unwrap();
            let path = output.path().join("live.mkv");
            assert_eq!(final_state, State::Done(path.clone()), "{manifest}");
            for (track, present) in [("0:v:0", video_track), ("0:a:0", audio_track)] {
                let decoded = Command::new(&ffmpeg)
                    .args(["-v", "error", "-xerror", "-i"])
                    .arg(&path)
                    .args(["-map", track, "-f", "null", "-"])
                    .output()
                    .unwrap();
                let stderr = String::from_utf8_lossy(&decoded.stderr);
                if present {
                    assert!(decoded.status.success(), "{manifest} {track}: {stderr}");
                } else {
                    assert!(
                        stderr.contains("matches no streams"),
                        "{manifest} {track}: {stderr}"
                    );
                }
            }
        }
    }
}
