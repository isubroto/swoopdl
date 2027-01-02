//! Local conversion, explicit URL fetches and opt-in provider downloads.
use crate::video::audio;
mod library;
mod metadata;
use anyhow::{Context, Result, bail, ensure};
use futures::stream::{FuturesUnordered, StreamExt};
pub use library::tagged_urls;
pub use metadata::Metadata;
use sdl_music::{Options, Song, matching, text};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

struct ManagedSearch;

impl sdl_music::providers::SearchBackend for ManagedSearch {
    fn flat(&self, request: String) -> sdl_music::providers::ProviderFuture<'_, serde_json::Value> {
        Box::pin(async move {
            let (tx, rx) = tokio::sync::oneshot::channel();
            tokio::task::spawn_blocking(move || {
                let result = flat_search(&request, || tx.is_closed());
                let _ = tx.send(result);
            });
            rx.await.context("Search worker stopped")?
        })
    }
}

fn flat_search(request: &str, cancelled: impl Fn() -> bool) -> Result<serde_json::Value> {
    let yt = crate::tools_dir()
        .and_then(|dir| crate::installed(&dir))
        .context("yt-dlp is not installed (install-ytdlp)")?;
    let args = [
        "--flat-playlist",
        "--skip-download",
        "--dump-single-json",
        "--no-progress",
        "--socket-timeout",
        "12",
        "--retries",
        "1",
    ]
    .map(str::to_owned);
    let mut command = crate::proc::ytdlp(&yt.exe, &[], &args, request)
        .map_err(|_| anyhow::anyhow!("Invalid search settings or adapter"))?;
    command.env_remove("SDL_SPOTIFY_TOKEN");
    let data = crate::proc::output_limited(
        command,
        "yt-dlp",
        std::time::Duration::from_secs(45),
        8 * 1024 * 1024,
        cancelled,
    )
    .map_err(|_| anyhow::anyhow!("yt-dlp metadata search failed"))?;
    Ok(serde_json::from_slice(&data)?)
}

/// Both CLI matching and provider downloads use the same managed search helpers.
pub async fn find(
    song: &Song,
    audio: &[String],
    options: &matching::SearchOptions<'_>,
) -> Result<Option<matching::Match>> {
    matching::find_using(song, audio, options, &ManagedSearch).await
}

pub enum Source {
    Local(PathBuf),
    Provider(Provider),
    Url(RemoteAudio),
}

pub struct Provider {
    pub audio: Vec<String>,
    pub search_query: Option<String>,
    pub only_verified_results: bool,
    pub options: audio::Options,
    pub ffmpeg_args: String,
}

impl Provider {
    async fn resolve(&self, song: &Song, filter: bool) -> Result<String> {
        if let Some(url) = song.fields.get("download_url").and_then(|v| v.as_str())
            && !url.trim().is_empty()
        {
            return Ok(url.trim().to_owned());
        }
        let options = matching::SearchOptions {
            search_query: self.search_query.as_deref(),
            only_verified_results: self.only_verified_results,
            dont_filter_results: !filter,
        };
        Ok(find(song, &self.audio, &options)
            .await?
            .context("No matching track")?
            .url)
    }
}

fn copy_audio(input: &Path, format: &str, bitrate: &str, provider: bool) -> bool {
    input.extension().is_some_and(|ext| {
        (matches!(bitrate, "auto" | "disable") && ext.eq_ignore_ascii_case(format))
            || (provider
                && bitrate == "disable"
                && format == "opus"
                && ext.eq_ignore_ascii_case("webm"))
    })
}

fn encoder_args(input: &str) -> Result<Vec<String>> {
    let args = shlex::split(input).context("Invalid quoting in --ffmpeg-args")?;
    // Only output audio settings. Never accept extra files, protocols or filter scripts.
    for pair in args.chunks(2) {
        ensure!(pair.len() == 2, "Missing FFmpeg option value");
        let value = &pair[1];
        ensure!(!value.is_empty(), "Missing FFmpeg option value");
        let valid = match pair[0].as_str() {
            "-ar" | "-ac" | "-compression_level" | "-threads" | "-q:a" => {
                value.parse::<u32>().is_ok()
            }
            "-b:a" => value
                .strip_suffix('k')
                .unwrap_or(value)
                .parse::<u32>()
                .is_ok(),
            "-sample_fmt" | "-vbr" | "-application" | "-cutoff" => {
                value.chars().all(|c| c.is_ascii_alphanumeric())
            }
            "-af" => value.split(',').all(|filter| {
                let (name, params) = filter.split_once('=').unwrap_or((filter, ""));
                matches!(
                    name,
                    "volume" | "loudnorm" | "aresample" | "highpass" | "lowpass" | "afade"
                ) && params
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || ".:+-=_".contains(c))
            }),
            _ => false,
        };
        ensure!(valid, "Unsupported audio option in --ffmpeg-args");
    }
    Ok(args)
}

pub struct Job {
    pub source: Source,
    pub directory: PathBuf,
    pub opts: Options,
    pub cover: Option<PathBuf>,
    pub lyrics: Option<String>,
    pub metadata_only: bool,
}

#[derive(serde::Serialize)]
pub struct Outcome {
    #[serde(skip)]
    pub lrc_written: bool,
    pub url: String,
    pub path: PathBuf,
    pub skipped: bool,
    pub skip_reason: Option<&'static str>,
    pub error: Option<String>,
}

pub struct RemoteAudio {
    pub url: String,
    pub options: audio::Options,
}

fn codec(format: &str) -> Result<&'static str> {
    Ok(match format {
        "mp3" => "libmp3lame",
        "flac" => "flac",
        "wav" => "pcm_s16le",
        "m4a" => "aac",
        "opus" => "libopus",
        "ogg" => "libvorbis",
        _ => bail!("Unsupported audio format"),
    })
}

fn tags(song: &Song, sep: &str) -> Vec<(&'static str, String)> {
    let mut tags = vec![
        ("title", song.name.clone()),
        ("artist", song.artists.join(sep)),
        ("purl", song.url.clone()),
    ];
    for (key, field) in [
        ("album", "album_name"),
        ("album_artist", "album_artist"),
        ("date", "date"),
        ("ISRC", "isrc"),
        ("publisher", "publisher"),
        ("copyright", "copyright_text"),
        ("track", "track_number"),
        ("disc", "disc_number"),
    ] {
        if let Some(value) = song.fields.get(field) {
            let mut value = match value {
                serde_json::Value::String(v) => v.clone(),
                serde_json::Value::Number(n) => n.to_string(),
                _ => continue,
            };
            if matches!(key, "disc" | "track")
                && let Some(total) = song
                    .fields
                    .get(if key == "disc" {
                        "disc_count"
                    } else {
                        "tracks_count"
                    })
                    .and_then(|n| n.as_u64())
                    .filter(|&n| n > 0)
            {
                value.push_str(&format!("/{total}"));
            }
            if !value.is_empty() {
                tags.push((key, value));
            }
        }
    }
    if let Some(genres) = song.fields.get("genres").and_then(|g| g.as_array()) {
        tags.push((
            "genre",
            genres
                .iter()
                .filter_map(|g| g.as_str())
                .collect::<Vec<_>>()
                .join(sep),
        ));
    }
    tags
}

fn auto_rate(format: &str, bits: Option<u64>) -> String {
    let max = match format {
        "mp3" | "ogg" => 320,
        "opus" => 510,
        _ => 512,
    };
    let kbps = bits.map(|b| b / 1000).filter(|&b| b > 0).unwrap_or(128);
    format!("{}k", kbps.min(max))
}

async fn source_rate(tool: &crate::Installed, input: &Path) -> Option<u64> {
    let probe = tool
        .exe
        .with_file_name(format!("ffprobe{}", std::env::consts::EXE_SUFFIX));
    let mut cmd = crate::local_media::media_input(&probe, input, true).ok()?;
    cmd.env_remove("SDL_SPOTIFY_TOKEN")
        .env_remove("GENIUS_ACCESS_TOKEN")
        .args([
            "-select_streams",
            "a:0",
            "-show_entries",
            "stream=bit_rate",
            "-of",
            "csv=p=0",
        ]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let output = tokio::process::Command::from(cmd)
        .kill_on_drop(true)
        .output()
        .await
        .ok()?;
    if !output.status.success() {
        return None;
    }
    std::str::from_utf8(&output.stdout)
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn prepare_parent(root: &Path, path: &Path) -> Result<()> {
    let parent = path.parent().context("Missing output directory")?;
    let mut current = root.to_owned();
    for part in parent.strip_prefix(root)? {
        current.push(part);
        if let Err(err) = std::fs::create_dir(&current)
            && err.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(err.into());
        }
        ensure!(
            current.symlink_metadata()?.is_dir()
                && current.canonicalize()?.starts_with(root.canonicalize()?),
            "Unsafe output directory"
        );
    }
    ensure!(
        !path.symlink_metadata().is_ok_and(|m| m.is_symlink()),
        "Unsafe output symlink"
    );
    Ok(())
}

impl Job {
    fn source_for(source: &Path, song: &Song) -> Result<PathBuf> {
        if !source.is_dir() {
            return Ok(source.to_owned());
        }
        let id = sdl_music::catalog::track_id(&song.url)?;
        for ext in ["flac", "wav", "m4a", "opus", "ogg", "mp3", "webm", "aac"] {
            let path = source.join(format!("{id}.{ext}"));
            if path.symlink_metadata().is_ok_and(|m| m.is_file()) {
                return Ok(path);
            }
        }
        bail!("No local audio for {id}")
    }

    async fn render(
        &self,
        tool: &crate::Installed,
        song: &Song,
        path: &Path,
        extra: &[String],
        settings: &Metadata,
    ) -> Result<(bool, bool)> {
        let opts = &self.opts;
        prepare_parent(&self.directory, path)?;
        if path.try_exists()? && opts.overwrite == "skip" && !settings.force_update {
            return Ok((true, false));
        }
        let retag = (opts.overwrite == "metadata"
            || (settings.force_update && opts.overwrite == "skip"))
            && path.is_file();
        let mut tagged = song.clone();
        let mut staged = None;
        let input = if retag {
            path.to_owned()
        } else if let Source::Local(source) = &self.source {
            Self::source_for(source, song)?
        } else {
            sdl_music::catalog::track_id(&song.url)?;
            let yt = crate::tools_dir()
                .and_then(|dir| crate::installed(&dir))
                .context("Install yt-dlp in Swoopdl first")?;
            let resolved;
            let (url, options) = match &self.source {
                Source::Url(remote) => (&remote.url, &remote.options),
                Source::Provider(provider) => {
                    resolved = provider.resolve(song, opts.filter_results).await?;
                    (&resolved, &provider.options)
                }
                Source::Local(_) => unreachable!(),
            };
            let download =
                audio::Download::start(&yt.exe, &tool.exe, url, song, &opts.format, options)?;
            tagged
                .fields
                .insert("download_url".into(), url.clone().into());
            staged.insert(download.finish().await?).path.clone()
        };
        ensure!(
            retag || !path.exists() || path.canonicalize()? != input.canonicalize()?,
            "Choose a different output path"
        );
        if settings.ytm_data
            && let Some(file) = &staged
        {
            file.apply_metadata(&mut tagged);
        }
        let song = &tagged;
        // Windows file moves need an extended path beyond MAX_PATH. Resolve only
        // the checked parent so the destination still obeys no-clobber semantics.
        #[cfg(windows)]
        use std::os::windows::ffi::OsStrExt;
        #[cfg(windows)]
        let extended;
        #[cfg(windows)]
        let path = if std::path::absolute(path)?.as_os_str().encode_wide().count() >= 260 {
            extended = path
                .parent()
                .context("Missing output directory")?
                .canonicalize()?
                .join(path.file_name().context("Missing output filename")?);
            extended.as_path()
        } else {
            path
        };
        let temp = tempfile::Builder::new()
            .suffix(&format!(".{}", opts.format))
            .tempfile_in(path.parent().context("Missing output directory")?)?
            .into_temp_path();
        let mut cmd = crate::local_media::ffmpeg_input(tool, &input)?;
        cmd.env_remove("SDL_SPOTIFY_TOKEN")
            .env_remove("GENIUS_ACCESS_TOKEN");
        cmd.args(["-map", "0:a:0"]);
        if !settings.skip_album_art
            && self.cover.is_none()
            && matches!(opts.format.as_str(), "mp3" | "m4a" | "flac")
        {
            cmd.args([
                "-map",
                "0:v:0?",
                "-c:v",
                "copy",
                "-disposition:v:0",
                "attached_pic",
            ]);
        }
        let copy = retag
            || self.metadata_only
            || (extra.is_empty()
                && copy_audio(
                    &input,
                    &opts.format,
                    &opts.bitrate,
                    matches!(self.source, Source::Provider(_)),
                ));
        cmd.args(["-c:a", if copy { "copy" } else { codec(&opts.format)? }]);
        if !copy {
            if opts.format == "flac" {
                cmd.args(["-sample_fmt", "s16"]);
            }
            if !matches!(opts.format.as_str(), "flac" | "wav") {
                match opts.bitrate.as_str() {
                    "disable" => {}
                    "auto" => {
                        let bits = match staged.as_ref().and_then(|file| file.bits_per_second) {
                            Some(rate) => Some(rate),
                            None if matches!(self.source, Source::Provider(_)) => None,
                            None => source_rate(tool, &input).await,
                        };
                        cmd.arg("-b:a").arg(auto_rate(&opts.format, bits));
                    }
                    q if q.len() == 1 && q.as_bytes()[0].is_ascii_digit() => {
                        cmd.args(["-q:a", q]);
                    }
                    rate => {
                        ensure!(
                            rate.trim_end_matches('k').parse::<u32>().is_ok(),
                            "Invalid bitrate"
                        );
                        cmd.args(["-b:a", rate]);
                    }
                }
            }
        }
        let enrich = matches!(self.source, Source::Provider(_))
            || self.cover.is_some()
            || self.lyrics.is_some()
            || settings.generate_lrc
            || settings.force_update
            || settings.ytm_data
            || !settings.providers.is_empty();
        for (tag, value) in tags(song, &opts.id3_separator) {
            if enrich && matches!(tag, "purl" | "publisher") {
                continue;
            }
            let tag = if tag == "ISRC" && opts.format == "mp3" {
                "TSRC"
            } else {
                tag
            };
            cmd.arg("-metadata").arg(format!("{tag}={value}"));
        }
        if !copy {
            cmd.args(extra);
        }
        cmd.arg("-y").arg(&temp);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let result = tokio::process::Command::from(cmd)
            .kill_on_drop(true)
            .output()
            .await
            .context("Starting FFmpeg")?;
        ensure!(
            result.status.success(),
            "FFmpeg failed: {}",
            String::from_utf8_lossy(&result.stderr).trim()
        );
        let mut lrc = None;
        if enrich {
            let extras = settings.load(song, self).await?;
            if settings.generate_lrc {
                lrc = extras.lrc.clone();
            }
            metadata::write(&temp, song, opts, extras, settings.skip_album_art)
                .context("Writing audio tags")?;
        }
        if opts.overwrite == "force" || retag {
            temp.persist(path)?;
        } else {
            temp.persist_noclobber(path)?;
        }
        if let Some(text) = &lrc {
            sdl_music::lyrics::synced::write(&path.with_extension("lrc"), text)
                .context("Audio saved, lyrics failed")?;
        }
        Ok((false, lrc.is_some()))
    }

    pub async fn run_installed(self, tracks: Vec<Song>) -> Result<Vec<Outcome>> {
        self.run_with_metadata(tracks, Metadata::default()).await
    }

    pub async fn run_with_metadata(
        self,
        tracks: Vec<Song>,
        settings: Metadata,
    ) -> Result<Vec<Outcome>> {
        let tool = crate::tools_dir()
            .and_then(|dir| crate::ffmpeg::installed(&dir))
            .context("Install FFmpeg in Swoopdl first")?;
        self.run_with_tool(tool, tracks, settings).await
    }

    pub async fn run(self, tool: crate::Installed, tracks: Vec<Song>) -> Result<Vec<Outcome>> {
        self.run_with_tool(tool, tracks, Metadata::default()).await
    }

    pub async fn run_with_tool(
        self,
        tool: crate::Installed,
        tracks: Vec<Song>,
        settings: Metadata,
    ) -> Result<Vec<Outcome>> {
        self.run_with_progress(tool, tracks, settings, |_, _| {})
            .await
    }

    pub async fn run_with_progress(
        self,
        tool: crate::Installed,
        tracks: Vec<Song>,
        settings: Metadata,
        mut on_done: impl FnMut(usize, &Outcome),
    ) -> Result<Vec<Outcome>> {
        let settings = &settings;
        codec(&self.opts.format)?;
        ensure!(self.opts.threads > 0, "Threads must be positive");
        ensure!(
            matches!(self.opts.overwrite.as_str(), "force" | "metadata" | "skip"),
            "Invalid overwrite policy"
        );
        let extra = match &self.source {
            Source::Local(source) => {
                ensure!(
                    source.is_dir() || (source.is_file() && tracks.len() == 1),
                    "Select a local file for one track or a directory for a batch"
                );
                Vec::new()
            }
            Source::Url(_) => {
                ensure!(
                    tracks.len() == 1 && !self.metadata_only,
                    "Select one track for an audio URL"
                );
                Vec::new()
            }
            Source::Provider(provider) => {
                ensure!(!self.metadata_only, "Metadata requires local audio");
                encoder_args(&provider.ffmpeg_args)?
            }
        };
        ensure!(
            tracks.len() <= 1 || (self.cover.is_none() && self.lyrics.is_none()),
            "Cover and lyrics require a single track"
        );
        ensure!(
            self.opts.output.split(['/', '\\']).all(|part| {
                !matches!(part.trim(), "" | "." | "..")
                    && !matches!(part.as_bytes(), [b'a'..=b'z' | b'A'..=b'Z', b':', ..])
            }),
            "Invalid output filename or extension"
        );
        std::fs::create_dir_all(&self.directory)?;
        ensure!(
            self.opts.max_filename_length > self.opts.format.len() + 1,
            "Filename limit must fit a name and extension"
        );
        let index_root = self.directory.clone();
        let index_opts = self.opts.clone();
        let scanned =
            tokio::task::spawn_blocking(move || library::scan(&index_root, &index_opts)).await??;
        let mut names = HashSet::new();
        // Dropping the batch also drops each supervised download on cancellation.
        let mut jobs = FuturesUnordered::new();
        let mut results = Vec::new();
        let mut completed = |(index, row): (usize, Outcome)| {
            on_done(index, &row);
            results.push((index, row));
        };
        let (job, tool, extra) = (&self, &tool, &extra);
        for (index, song) in tracks.into_iter().enumerate() {
            let opts = &job.opts;
            if opts.skip_explicit && song.explicit {
                continue;
            }
            let name = text::filename(&song, opts);
            if !name.ends_with(&format!(".{}", opts.format))
                || name.contains('\0')
                || name.split('/').any(|part| {
                    part.is_empty() || part.starts_with('.') || part.contains([':', '\\'])
                })
            {
                completed((
                    index,
                    Outcome {
                        lrc_written: false,
                        url: song.url,
                        path: PathBuf::new(),
                        skipped: false,
                        skip_reason: None,
                        error: Some("Invalid output filename or extension".into()),
                    },
                ));
                continue;
            }
            let path = job.directory.join(&name);
            let unique = names.insert(name.to_lowercase());
            let scanned = scanned.get(&song.url);
            let mut path = path;
            let mut reason = if unique {
                "skipped (already exists)"
            } else {
                "skipped (duplicate output path)"
            };
            if jobs.len() >= opts.threads {
                completed(jobs.next().await.context("Missing job")?);
            }
            let render = async move {
                let result = if unique {
                    async {
                        prepare_parent(&job.directory, &path)?;
                        if opts.respect_skip_file && library::marker(&path).try_exists()? {
                            reason = "skipped (skip file)";
                            return Ok((true, false));
                        }
                        if opts.overwrite == "skip"
                            && !settings.force_update
                            && let Some(existing) = library::detect(&path, opts, scanned)?
                        {
                            path = existing;
                            reason = "skipped (detected existing audio)";
                            return Ok((true, false));
                        }
                        let skipped = job.render(tool, &song, &path, extra, settings).await?;
                        if !skipped.0 && opts.create_skip_file {
                            match std::fs::File::create_new(library::marker(&path)) {
                                Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => {
                                    return Err(anyhow::Error::from(e)
                                        .context("Audio saved, skip file failed"));
                                }
                                _ => {}
                            }
                        }
                        Ok(skipped)
                    }
                    .await
                } else {
                    Ok((true, false))
                };
                (
                    index,
                    Outcome {
                        lrc_written: matches!(result, Ok((_, true))),
                        url: song.url,
                        path,
                        skipped: matches!(result, Ok((true, false))),
                        skip_reason: matches!(result, Ok((true, false))).then_some(reason),
                        error: result.err().map(|e| e.to_string()),
                    },
                )
            };
            jobs.push(render);
        }
        while let Some(row) = jobs.next().await {
            completed(row);
        }
        results.sort_by_key(|(index, _)| *index);
        Ok(results.into_iter().map(|(_, row)| row).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_bitrate_copy_policy() {
        let webm = Path::new("source.webm");
        assert!(copy_audio(webm, "opus", "disable", true));
        assert!(!copy_audio(webm, "opus", "auto", true));
        assert!(!copy_audio(webm, "opus", "disable", false));
        for provider in [true, false] {
            let input = Path::new("source.m4a");
            assert!(copy_audio(input, "m4a", "auto", provider));
            assert!(copy_audio(input, "m4a", "disable", provider));
            assert!(!copy_audio(input, "m4a", "192k", provider));
        }
    }

    #[test]
    fn audio_encoder_options() {
        assert_eq!(
            encoder_args("-af 'volume=0.5,aresample=48000' -ac 2").unwrap(),
            ["-af", "volume=0.5,aresample=48000", "-ac", "2"]
        );
        for bad in [
            "-i secret",
            "-ac",
            "-af amovie=file",
            "-ar 44100 outside.wav",
            "-af '",
        ] {
            assert!(encoder_args(bad).is_err());
        }
    }

    #[tokio::test]
    async fn saved_url_precedes_search() {
        let mut song: Song = serde_json::from_value(serde_json::json!({
            "url":"https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp",
            "name":"Example","artists":["Artist"],"explicit":false,
            "download_url":"https://example.org/test.wav"
        }))
        .unwrap();
        let provider = Provider {
            audio: vec!["unavailable".into()],
            search_query: None,
            only_verified_results: false,
            options: Default::default(),
            ffmpeg_args: String::new(),
        };
        assert_eq!(
            provider.resolve(&song, true).await.unwrap(),
            "https://example.org/test.wav"
        );
        song.fields.remove("download_url");
        assert!(
            provider
                .resolve(&song, true)
                .await
                .unwrap_err()
                .to_string()
                .contains("unavailable")
        );
    }
    #[test]
    fn spotdl_encoder_choices() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../music/tests/fixtures/reference.json"))
                .unwrap();
        for case in fixture["ffmpeg"].as_array().unwrap() {
            let format = case["format"].as_str().unwrap();
            let args = case["args"].as_array().unwrap();
            let encoder = args
                .windows(2)
                .find(|pair| pair[0] == "-c:a" || pair[0] == "-codec:a")
                .unwrap()[1]
                .as_str()
                .unwrap();
            if encoder == "copy" {
                // Local conversion has a separate stream-copy policy.
                assert!(matches!(
                    (case["source"].as_str().unwrap(), format),
                    ("webm", "opus") | ("m4a", "m4a")
                ));
            } else {
                assert_eq!(codec(format).unwrap(), encoder);
            }
        }
    }

    #[test]
    fn auto_uses_source_rate() {
        assert_eq!(auto_rate("mp3", Some(192999)), "192k");
        assert_eq!(auto_rate("mp3", None), "128k");
        assert_eq!(auto_rate("mp3", Some(1411200)), "320k");
    }

    #[tokio::test]
    async fn duplicate_and_unsafe_paths() {
        let dir = tempfile::tempdir().unwrap();
        let song: Song = serde_json::from_value(serde_json::json!({
            "name":"Title","artists":["Artist"],"explicit":false,
            "url":"https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp"
        }))
        .unwrap();
        let tool = crate::Installed {
            version: "test".into(),
            exe: "unused".into(),
        };
        let job = |output: &str| Job {
            source: Source::Local(dir.path().into()),
            directory: dir.path().into(),
            opts: Options {
                output: output.into(),
                ..Default::default()
            },
            cover: None,
            lyrics: None,
            metadata_only: false,
        };
        std::fs::write(dir.path().join("Title.mp3"), []).unwrap();
        let rows = job("{title}.mp3")
            .run(tool.clone(), vec![song.clone(), song.clone()])
            .await
            .unwrap();
        assert_eq!(rows[0].skip_reason, Some("skipped (already exists)"));
        assert_eq!(rows[1].skip_reason, Some("skipped (duplicate output path)"));
        let mut dots = song.clone();
        dots.name = "...".into();
        let mut events = Vec::new();
        let rows = job("{title}.{output-ext}")
            .run_with_progress(
                tool.clone(),
                vec![dots, song.clone()],
                Metadata::default(),
                |i, row| events.push((i, row.error.is_some(), row.skipped)),
            )
            .await
            .unwrap();
        assert_eq!(events, [(0, true, false), (1, false, true)]);
        assert_eq!(rows.len(), 2);
        assert!(!rows[0].skipped);
        assert_eq!(
            rows[0].error.as_deref(),
            Some("Invalid output filename or extension")
        );
        assert_eq!(rows[1].skip_reason, Some("skipped (already exists)"));
        for template in [
            "../{title}.mp3",
            "/{title}.mp3",
            "Artist/../{title}.mp3",
            "./{title}.mp3",
            r"C:\{title}.mp3",
        ] {
            assert!(
                job(template)
                    .run(tool.clone(), vec![song.clone()])
                    .await
                    .is_err()
            );
        }
    }

    #[tokio::test]
    async fn local_audio_formats() {
        let Some(exe) = std::env::var_os("SDL_TEST_FFMPEG") else {
            return;
        };
        let tool = crate::Installed {
            version: "test".into(),
            exe: exe.into(),
        };
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("silence.wav");
        assert!(
            std::process::Command::new(&tool.exe)
                .args([
                    "-loglevel",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "anullsrc",
                    "-t",
                    "0.2"
                ])
                .arg(&source)
                .status()
                .unwrap()
                .success()
        );
        let song:Song=serde_json::from_value(serde_json::json!({"name":"Test title","isrc":"USABC1234567","artists":["Example"],"url":"https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp","explicit":false,
            "album_name":"Record","album_artist":"Example","date":"2025-02-03","publisher":"Test label","track_number":2,"tracks_count":5,"disc_number":1,"disc_count":2,"genres":["pop"],"popularity":72,"copyright_text":"Example","download_url":"https://example.org/source"})).unwrap();
        let mut ready = song.clone();
        ready.name = "...Ready For It?".into();
        std::fs::copy(&source, dir.path().join("3n3Ppam7vgaVa1iaRUc9Lp.wav")).unwrap();
        let batch = Job {
            source: Source::Local(dir.path().into()),
            directory: dir.path().into(),
            opts: Options {
                output: "{title}.{output-ext}".into(),
                ..Default::default()
            },
            metadata_only: false,
            cover: None,
            lyrics: None,
        };
        let mut dots = song.clone();
        dots.name = "...".into();
        let rows = batch.run(tool.clone(), vec![dots, ready]).await.unwrap();
        assert!(rows[0].error.is_some());
        assert_eq!(rows[1].error, None);
        assert!(dir.path().join("Ready For It.mp3").is_file());

        #[cfg(windows)]
        for (title, expected) in [
            ("CON".to_owned(), "_CON.mp3".to_owned()),
            ("夜".repeat(120), format!("{}.mp3", "夜".repeat(83))),
        ] {
            let mut track = song.clone();
            track.name = title;
            let directory = dir.path().join("long".repeat(45));
            let job = Job {
                source: Source::Local(source.clone()),
                directory: directory.clone(),
                opts: Options {
                    output: "{title}.{output-ext}".into(),
                    ..Default::default()
                },
                metadata_only: false,
                cover: None,
                lyrics: None,
            };
            let rows = job.run(tool.clone(), vec![track]).await.unwrap();
            assert_eq!(rows[0].error, None);
            assert!(directory.join(expected).is_file());
        }

        let cover = dir.path().join("cover.png");
        assert!(
            std::process::Command::new(&tool.exe)
                .args([
                    "-loglevel",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=blue:size=64x64",
                    "-frames:v",
                    "1"
                ])
                .arg(&cover)
                .status()
                .unwrap()
                .success()
        );
        for (format, expected_codec) in [
            ("mp3", "mp3"),
            ("flac", "flac"),
            ("m4a", "aac"),
            ("ogg", "vorbis"),
            ("opus", "opus"),
            ("wav", "pcm_s16le"),
        ] {
            let job = || Job {
                source: Source::Local(source.clone()),
                directory: dir.path().into(),
                opts: Options {
                    format: format.into(),
                    output: "{artist}/Record/{title}.{output-ext}".into(),
                    bitrate: "auto".into(),
                    ..Default::default()
                },
                metadata_only: false,
                cover: Some(cover.clone()),
                lyrics: Some("[00:00.00]Test annotation".into()),
            };
            let rows = job().run(tool.clone(), vec![song.clone()]).await.unwrap();
            assert_eq!(rows[0].error, None);
            if crate::ffmpeg::has_probe(&tool.exe) {
                let probe = tool
                    .exe
                    .with_file_name(format!("ffprobe{}", std::env::consts::EXE_SUFFIX));
                let result = std::process::Command::new(probe)
                    .args([
                        "-v",
                        "error",
                        "-select_streams",
                        "a:0",
                        "-show_entries",
                        "stream=codec_name",
                        "-of",
                        "csv=p=0",
                    ])
                    .arg(&rows[0].path)
                    .output()
                    .unwrap();
                assert!(
                    result.status.success(),
                    "{format}: {}",
                    String::from_utf8_lossy(&result.stderr)
                );
                assert_eq!(
                    String::from_utf8_lossy(&result.stdout).trim(),
                    expected_codec,
                    "{format}"
                );
            }
            if let Some(out) = std::env::var_os("SDL_TEST_TAG_DUMP") {
                std::fs::copy(
                    &rows[0].path,
                    Path::new(&out).join(format!("sample.{format}")),
                )
                .unwrap();
                std::fs::copy(&cover, Path::new(&out).join("cover.png")).unwrap();
                std::fs::write(
                    Path::new(&out).join("song.json"),
                    serde_json::to_vec(&song).unwrap(),
                )
                .unwrap();
            }
            assert!(
                rows[0]
                    .path
                    .ends_with(format!("Example/Record/Test title.{format}"))
            );
            if format == "mp3" {
                let raw = std::fs::read(&rows[0].path).unwrap();
                assert!(raw.windows(4).any(|w| w == b"TSRC"));
                if crate::ffmpeg::has_probe(&tool.exe) {
                    assert_eq!(source_rate(&tool, &rows[0].path).await, Some(320000));
                }
            }
            let info = std::process::Command::new(&tool.exe)
                .arg("-i")
                .arg(&rows[0].path)
                .args(["-f", "null", "-"])
                .output()
                .unwrap();
            assert!(
                info.status.success()
                    && String::from_utf8_lossy(&info.stderr).contains("Test title"),
                "{format}: {}",
                String::from_utf8_lossy(&info.stderr)
            );
            if format != "wav" {
                assert!(
                    String::from_utf8_lossy(&info.stderr).contains("attached pic"),
                    "{format}: {}",
                    String::from_utf8_lossy(&info.stderr)
                );
            }
            assert!(job().run(tool.clone(), vec![song.clone()]).await.unwrap()[0].skipped);
            let mut meta = job();
            meta.source = Source::Local(rows[0].path.clone());
            meta.directory = dir.path().join("tagged");
            meta.metadata_only = true;
            meta.cover = None;
            let tagged = meta.run(tool.clone(), vec![song.clone()]).await.unwrap();
            assert_eq!(tagged[0].error, None);
            let before = std::fs::read(&rows[0].path).unwrap();
            let mut bad = job();
            let invalid = dir.path().join("not-audio.txt");
            std::fs::write(&invalid, "invalid audio").unwrap();
            bad.source = Source::Local(invalid);
            bad.opts.overwrite = "force".into();
            assert!(
                bad.run(tool.clone(), vec![song.clone()]).await.unwrap()[0]
                    .error
                    .is_some()
            );
            assert_eq!(std::fs::read(&rows[0].path).unwrap(), before);
        }
    }
}

#[tokio::test]
#[ignore = "live provider metadata only, needs installed yt-dlp"]
async fn live_provider_metadata() -> Result<()> {
    let mut song: Song = serde_json::from_value(
        serde_json::json!({"name":"space sounds","artists":["NASA"],"explicit":false,"duration":70,"url":"https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp"}),
    )?;
    let mut failures = vec![];
    for (name, query) in [
        ("youtube", "NASA space sounds"),
        ("soundcloud", "NASA space sounds"),
        ("bandcamp", "field recording"),
        ("piped", "NASA"),
    ] {
        song.name = query.into();
        let options = matching::SearchOptions {
            dont_filter_results: true,
            search_query: Some("{title}"),
            ..Default::default()
        };
        match find(&song, &[name.to_string()], &options).await {
            Ok(Some(hit)) => {
                assert_eq!(hit.candidate.source, name);
                assert!(hit.url.starts_with("https://"));
                println!("{name} OK");
            }
            other => {
                println!("{name} {other:?}");
                failures.push(name);
            }
        }
    }
    ensure!(failures.is_empty(), "Unavailable metadata: {failures:?}");
    Ok(())
}
