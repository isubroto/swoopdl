//! Single-source audio staging. The caller owns the private directory through conversion.
use super::{Meter, PROGRESS, Progress, State, VideoJob, proc};
use anyhow::{Context, Result, ensure};
use std::{
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Default)]
pub struct Options {
    pub cookie_file: Option<PathBuf>,
    pub proxy: Option<String>,
    pub sponsor_block: bool,
    pub yt_dlp_args: String,
}

fn selector(format: &str) -> &'static str {
    match format {
        "m4a" => "bestaudio[ext=m4a]/bestaudio/best",
        "opus" => "bestaudio[ext=webm]/bestaudio/best",
        _ => "bestaudio/best",
    }
}

fn source_bits(abr: &str) -> Option<u64> {
    abr.parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.)
        .map(|v| (v * 1000.).round() as u64)
}

fn extras(input: &str) -> Result<Vec<String>> {
    let args = shlex::split(input).context("Invalid quoting in --yt-dlp-args")?;
    // Keep output, executable selection and the single input URL under our control.
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let (flag, value) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(k, v)| (k, Some(v)));
        match flag {
            "--force-ipv4" | "--force-ipv6" | "--no-warnings" | "--no-cache-dir"
            | "--geo-bypass"
                if value.is_none() => {}
            "--user-agent"
            | "--referer"
            | "--add-headers"
            | "--add-header"
            | "--extractor-args"
            | "--socket-timeout"
            | "--limit-rate"
            | "-r"
            | "--sleep-interval"
            | "--max-sleep-interval"
            | "--sleep-requests"
            | "--concurrent-fragments"
            | "-N"
            | "--http-chunk-size"
            | "--retry-sleep" => {
                let value = value.or_else(|| iter.next().map(String::as_str));
                ensure!(
                    value.is_some_and(|v| !v.is_empty() && !v.starts_with('-')),
                    "Missing yt-dlp option value"
                );
            }
            _ => anyhow::bail!("Unsupported audio option in --yt-dlp-args"),
        }
    }
    Ok(args)
}

fn check_runtime() -> Result<()> {
    let (name, path) = proc::youtube_runtime().context("Install Deno or Node.js for YouTube")?;
    let mut cmd = std::process::Command::new(path);
    cmd.arg("--version").env_remove("SDL_SPOTIFY_TOKEN");
    let output =
        proc::output(cmd, name, Duration::from_secs(5)).context("Checking JavaScript runtime")?;
    let text = String::from_utf8_lossy(&output);
    let version = text
        .split_whitespace()
        .find(|word| {
            word.trim_start_matches('v')
                .starts_with(|c: char| c.is_ascii_digit())
        })
        .context("Missing JavaScript runtime version")?;
    let mut parts = version
        .trim_start_matches('v')
        .split('.')
        .map(|v| v.parse::<u32>().unwrap_or_default());
    let version = (
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
    );
    let supported = match name {
        "deno" => version >= (2, 3, 0),
        "node" => version >= (22, 0, 0),
        "bun" => ((1, 2, 11)..=(1, 3, 14)).contains(&version),
        _ => false,
    };
    ensure!(supported, "YouTube requires Deno 2.3+ or Node.js 22+");
    Ok(())
}

pub struct Staged {
    _dir: tempfile::TempDir,
    pub path: PathBuf,
    pub bits_per_second: Option<u64>,
    metadata: serde_json::Value,
}

impl Staged {
    pub(crate) fn apply_metadata(&self, song: &mut sdl_music::Song) {
        let value = |key: &str| self.metadata[key].as_str().filter(|s| !s.trim().is_empty());
        if let Some(title) = value("track").or_else(|| value("title")) {
            song.name = title.into();
        }
        if let Some(artist) = value("artist").or_else(|| value("uploader")) {
            song.artists = vec![artist.into()];
            song.fields.insert("album_artist".into(), artist.into());
        }
        for (key, field) in [
            ("album", "album_name"),
            ("thumbnail", "cover_url"),
            ("duration", "duration"),
        ] {
            if let Some(v) = self.metadata.get(key).filter(|v| !v.is_null()) {
                song.fields.insert(field.into(), v.clone());
            }
        }
    }
}

pub struct Download {
    job: VideoJob,
    dir: Option<tempfile::TempDir>,
    id: String,
    output: tokio::sync::oneshot::Receiver<(Option<u64>, Option<String>, serde_json::Value)>,
}

impl Download {
    pub fn start(
        exe: &Path,
        ffmpeg: &Path,
        url: &str,
        song: &sdl_music::Song,
        format: &str,
        options: &Options,
    ) -> Result<Self> {
        let id = sdl_music::catalog::track_id(&song.url)?;
        let parsed = url::Url::parse(url).ok().context("Invalid audio URL")?;
        ensure!(
            matches!(parsed.scheme(), "http" | "https") && parsed.has_host(),
            "Expected an HTTP(S) audio URL"
        );
        if parsed
            .domain()
            .is_some_and(|d| d == "youtu.be" || d == "youtube.com" || d.ends_with(".youtube.com"))
        {
            check_runtime()?;
        }
        let dir = tempfile::Builder::new().prefix("sdl-audio-").tempdir()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))?;
        }
        let user = extras(&options.yt_dlp_args)?;
        let mut args: Vec<String> = [
            "--no-playlist",
            "--no-simulate",
            "--no-overwrites",
            "--retries",
            "5",
            "--fragment-retries",
            "5",
            "--newline",
            "--progress",
            "--progress-template",
            PROGRESS,
            "--print",
            "before_dl:SDLA %(abr)s",
            "--print",
            "before_dl:SDLM %(.{track,title,artist,uploader,album,duration,thumbnail})j",
            "--print",
            "after_move:SDLE %(ext)s",
            "--ffmpeg-location",
            ffmpeg.to_str().context("Invalid FFmpeg path")?,
            "-f",
            selector(format),
            "-o",
            &format!("{id}.%(ext)s"),
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        if let Some(path) = &options.cookie_file {
            ensure!(path.is_file(), "Cookie file unavailable");
            // yt-dlp writes its cookie jar back on exit. Preserve the user's file.
            std::fs::copy(path, dir.path().join("cookies.txt"))
                .context("Cannot stage cookie file")?;
            args.extend(["--cookies".into(), "cookies.txt".into()]);
        }
        if let Some(proxy) = &options.proxy {
            args.push(format!("--proxy={proxy}"));
        }
        if options.sponsor_block {
            args.extend([
                "--sponsorblock-remove".into(),
                "sponsor,intro,outro,selfpromo,preview,filler,interaction,music_offtopic".into(),
            ]);
        }
        let mut cmd = proc::ytdlp(exe, &user, &args, url)
            .map_err(|_| anyhow::anyhow!("Invalid yt-dlp settings or adapter"))?;
        cmd.current_dir(dir.path()).env_remove("SDL_SPOTIFY_TOKEN");
        let mut child =
            proc::spawn(cmd, "yt-dlp").map_err(|_| anyhow::anyhow!("Cannot start yt-dlp"))?;
        let stdout = child.child.stdout.take().expect("piped");
        let progress = Arc::new(Mutex::new(Progress {
            state: State::Running,
            downloaded: 0,
            total: None,
            speed: 0.,
            events: vec![],
            side_files: vec![],
            sub_problems: vec![],
            preview: None,
        }));
        let job = VideoJob {
            child: Arc::new(Mutex::new(Some(child))),
            progress: progress.clone(),
            recording: None,
        };
        let (tx, output) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let mut meter = Meter::new(None);
            let mut bits = None;
            let mut ext = None;
            let mut metadata = serde_json::Value::Null;
            for line in BufReader::new(stdout)
                .lines()
                .map_while(std::result::Result::ok)
            {
                if let Some(data) = line.strip_prefix("SDLP ") {
                    meter.line(data, &mut progress.lock().unwrap());
                } else if let Some(data) = line.strip_prefix("SDLM ") {
                    metadata = serde_json::from_str(data).unwrap_or_default();
                } else if let Some(data) = line.strip_prefix("SDLA ") {
                    bits = source_bits(data);
                } else if let Some(data) = line.strip_prefix("SDLE ") {
                    ext = Some(data.to_owned());
                }
            }
            let _ = tx.send((bits, ext, metadata));
        });
        Ok(Self {
            job,
            dir: Some(dir),
            id: id.into(),
            output,
        })
    }

    pub fn progress(&self) -> Progress {
        self.job.progress()
    }

    pub fn stop(&mut self) {
        self.job.stop();
        if let Some(mut child) = self.job.child.lock().unwrap().take() {
            let _ = child.child.wait();
        }
        self.dir.take();
    }

    pub async fn finish(mut self) -> Result<Staged> {
        let (bits_per_second, ext, metadata) =
            (&mut self.output).await.context("yt-dlp output closed")?;
        loop {
            let status = self
                .job
                .child
                .lock()
                .unwrap()
                .as_mut()
                .context("Download stopped")?
                .child
                .try_wait()?;
            if let Some(status) = status {
                // Never forward helper stderr: it may contain signed URLs or credentials.
                ensure!(status.success(), "yt-dlp audio download failed");
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let ext = ext.context("Missing yt-dlp audio extension")?;
        ensure!(
            !ext.is_empty() && ext.bytes().all(|b| b.is_ascii_alphanumeric()),
            "Invalid audio extension"
        );
        let dir = self.dir.take().context("Download stopped")?;
        let path = dir.path().join(format!("{}.{ext}", self.id));
        let stat = path.symlink_metadata().context("Missing staged audio")?;
        ensure!(stat.is_file() && stat.len() > 0, "Invalid staged audio");
        self.job.child.lock().unwrap().take();
        Ok(Staged {
            _dir: dir,
            path,
            bits_per_second,
            metadata,
        })
    }
}

impl Drop for Download {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn selectors_and_quoted_arguments() {
        assert_eq!(source_bits("159.875"), Some(159875));
        for unknown in ["NA", "0", "NaN", "inf"] {
            assert_eq!(source_bits(unknown), None);
        }
        assert_eq!(selector("opus"), "bestaudio[ext=webm]/bestaudio/best");
        assert_eq!(selector("m4a"), "bestaudio[ext=m4a]/bestaudio/best");
        assert_eq!(selector("mp3"), "bestaudio/best");
        assert_eq!(
            extras("--user-agent 'Example App' --force-ipv4").unwrap(),
            ["--user-agent", "Example App", "--force-ipv4"]
        );
        for bad in [
            "--exec something",
            "-o outside",
            "--user-agent '",
            "--proxy secret",
            "--",
            "--add-header x\n--exec y",
        ] {
            let error = extras(bad).unwrap_err().to_string();
            assert!(!error.contains("secret"));
        }
    }

    #[tokio::test]
    #[ignore = "requires installed yt-dlp and FFmpeg, uses only loopback"]
    async fn local_download_and_cancel() -> Result<()> {
        let tools = crate::tools_dir().unwrap();
        let yt = crate::installed(&tools).unwrap();
        let ff = crate::ffmpeg::installed(&tools).unwrap();
        let root = tempfile::tempdir()?;
        let wav = root.path().join("silence.wav");
        let mut cmd = std::process::Command::new(&ff.exe);
        cmd.args(["-f", "lavfi", "-i", "anullsrc", "-t", "0.5"])
            .arg(&wav);
        proc::output(cmd, "ffmpeg", Duration::from_secs(10))?;
        let bytes = std::fs::read(&wav)?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let base = format!("http://{}", listener.local_addr()?);
        let server = tokio::spawn(async move {
            let data = Arc::new(bytes);
            while let Ok((mut stream, _)) = listener.accept().await {
                let data = data.clone();
                tokio::spawn(async move {
                    let mut buf = [0; 4096];
                    let n = stream.read(&mut buf).await?;
                    let request = String::from_utf8_lossy(&buf[..n]);
                    if request.contains("/fail") {
                        stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await?;
                        return Ok::<_, std::io::Error>(());
                    }
                    let slow = request.contains("/slow");
                    let size = if slow { data.len() * 100 } else { data.len() };
                    stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n").as_bytes()).await?;
                    if !request.starts_with("HEAD") {
                        stream.write_all(&data).await?;
                        if slow {
                            tokio::time::sleep(Duration::from_secs(30)).await;
                        }
                    }
                    Ok(())
                });
            }
        });
        let song: sdl_music::Song = serde_json::from_value(serde_json::json!({
            "url":"https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp","name":"Silence",
            "artists":["Example"],"explicit":false
        }))?;
        let options = Options {
            proxy: Some(String::new()),
            ..Default::default()
        };
        let start = |name: &str| {
            Download::start(
                &yt.exe,
                &ff.exe,
                &format!("{base}/{name}.wav?token=private-test"),
                &song,
                "mp3",
                &options,
            )
        };
        let file = tokio::time::timeout(Duration::from_secs(25), start("ok")?.finish()).await??;
        assert!(file.metadata["title"].is_string());
        assert_eq!(file.path.file_name().unwrap(), "3n3Ppam7vgaVa1iaRUc9Lp.wav");
        assert_eq!(std::fs::read(&file.path)?, std::fs::read(&wav)?);
        let path = file.path.clone();
        drop(file);
        assert!(!path.exists());
        let mut running = start("slow")?;
        let dir = running.dir.as_ref().unwrap().path().to_owned();
        tokio::time::timeout(Duration::from_secs(15), async {
            while running.progress().downloaded == 0 {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await?;
        running.stop();
        assert_eq!(running.progress().state, State::Stopped);
        assert!(!dir.exists());
        let err = start("fail")?.finish().await.err().unwrap();
        assert!(!format!("{err:#}").contains("private-test"));
        let job = crate::music::Job {
            source: crate::music::Source::Url(crate::music::RemoteAudio {
                url: format!("{base}/ok.wav"),
                options,
            }),
            directory: root.path().join("out"),
            opts: sdl_music::Options {
                bitrate: "auto".into(),
                ..Default::default()
            },
            cover: None,
            lyrics: None,
            metadata_only: false,
        };
        let rows = job.run_installed(vec![song]).await?;
        assert_eq!(rows[0].error, None);
        assert!(rows[0].path.is_file());
        server.abort();
        Ok(())
    }
}
