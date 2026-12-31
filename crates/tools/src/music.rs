//! Process selected local files or one explicit remote URL. Catalog fields never select input paths.
use crate::video::audio;
use anyhow::{Context, Result, bail, ensure};
use sdl_music::{Options, Song, text};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::task::JoinSet;

pub struct Job {
    pub source: PathBuf,
    pub directory: PathBuf,
    pub opts: Options,
    pub cover: Option<PathBuf>,
    pub lyrics: Option<String>,
    pub metadata_only: bool,
}

#[derive(serde::Serialize)]
pub struct Outcome {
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
    cmd.env_remove("SDL_SPOTIFY_TOKEN").args([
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
    fn source_for(&self, song: &Song) -> Result<PathBuf> {
        if !self.source.is_dir() {
            return Ok(self.source.clone());
        }
        let id = sdl_music::catalog::track_id(&song.url)?;
        for ext in ["flac", "wav", "m4a", "opus", "ogg", "mp3", "webm", "aac"] {
            let path = self.source.join(format!("{id}.{ext}"));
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
        remote: Option<&RemoteAudio>,
    ) -> Result<bool> {
        let opts = &self.opts;
        prepare_parent(&self.directory, path)?;
        if path.try_exists()? && opts.overwrite == "skip" {
            return Ok(true);
        }
        let retag = opts.overwrite == "metadata" && path.is_file();
        let mut staged = None;
        let input = if retag {
            path.to_owned()
        } else if let Some(remote) = remote {
            let yt = crate::tools_dir()
                .and_then(|dir| crate::installed(&dir))
                .context("Install yt-dlp in Swoopdl first")?;
            let download = audio::Download::start(
                &yt.exe,
                &tool.exe,
                &remote.url,
                song,
                &opts.format,
                &remote.options,
            )?;
            staged.insert(download.finish().await?).path.clone()
        } else {
            self.source_for(song)?
        };
        ensure!(
            retag || !path.exists() || path.canonicalize()? != input.canonicalize()?,
            "Choose a different output path"
        );
        let temp = tempfile::Builder::new()
            .suffix(&format!(".{}", opts.format))
            .tempfile_in(path.parent().context("Missing output directory")?)?
            .into_temp_path();
        let mut cmd = crate::local_media::ffmpeg_input(tool, &input)?;
        cmd.env_remove("SDL_SPOTIFY_TOKEN");
        if let Some(cover) = &self.cover {
            ensure!(
                matches!(opts.format.as_str(), "mp3" | "m4a" | "flac"),
                "Cover art requires mp3, m4a or flac"
            );
            ensure!(cover.is_file(), "Cover must be a local JPEG or PNG");
            cmd.args([
                "-protocol_whitelist",
                "file",
                "-format_whitelist",
                "png_pipe,jpeg_pipe",
                "-i",
            ])
            .arg(std::path::absolute(cover)?);
            cmd.args([
                "-map",
                "0:a:0",
                "-map",
                "1:v:0",
                "-c:v",
                "copy",
                "-disposition:v:0",
                "attached_pic",
                "-metadata:s:v",
                "comment=Cover (front)",
            ]);
        } else {
            cmd.args(["-map", "0:a:0"]);
            if matches!(opts.format.as_str(), "mp3" | "m4a" | "flac") {
                cmd.args([
                    "-map",
                    "0:v:0?",
                    "-c:v",
                    "copy",
                    "-disposition:v:0",
                    "attached_pic",
                ]);
            }
        }
        let copy = retag
            || self.metadata_only
            || (matches!(opts.bitrate.as_str(), "auto" | "disable")
                && input
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case(&opts.format)));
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
        for (tag, value) in tags(song, &opts.id3_separator) {
            let tag = if tag == "ISRC" && opts.format == "mp3" {
                "TSRC"
            } else {
                tag
            };
            cmd.arg("-metadata").arg(format!("{tag}={value}"));
        }
        if let Some(lyrics) = &self.lyrics {
            cmd.arg("-metadata").arg(format!("lyrics={lyrics}"));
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
        if opts.overwrite == "force" || retag {
            temp.persist(path)?;
        } else {
            temp.persist_noclobber(path)?;
        }
        Ok(false)
    }

    pub async fn run_installed(self, tracks: Vec<Song>) -> Result<Vec<Outcome>> {
        self.run_with_source(tracks, None).await
    }

    pub async fn run_with_source(
        self,
        tracks: Vec<Song>,
        remote: Option<RemoteAudio>,
    ) -> Result<Vec<Outcome>> {
        let tool = crate::tools_dir()
            .and_then(|dir| crate::ffmpeg::installed(&dir))
            .context("Install FFmpeg in Swoopdl first")?;
        self.run_inner(tool, tracks, remote).await
    }

    pub async fn run(self, tool: crate::Installed, tracks: Vec<Song>) -> Result<Vec<Outcome>> {
        self.run_inner(tool, tracks, None).await
    }

    async fn run_inner(
        self,
        tool: crate::Installed,
        tracks: Vec<Song>,
        remote: Option<RemoteAudio>,
    ) -> Result<Vec<Outcome>> {
        codec(&self.opts.format)?;
        ensure!(self.opts.threads > 0, "Threads must be positive");
        ensure!(
            matches!(self.opts.overwrite.as_str(), "force" | "metadata" | "skip"),
            "Invalid overwrite policy"
        );
        if remote.is_some() {
            ensure!(
                tracks.len() == 1 && !self.metadata_only,
                "Select one track for an audio URL"
            );
        } else {
            ensure!(
                self.source.is_dir() || (self.source.is_file() && tracks.len() == 1),
                "Select a local file for one track or a directory for a batch"
            );
        }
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
        let mut names = HashSet::new();
        let mut jobs = JoinSet::new();
        let mut results = Vec::new();
        let shared = Arc::new((self, tool, remote));
        for (index, song) in tracks.into_iter().enumerate() {
            let opts = &shared.0.opts;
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
                results.push((
                    index,
                    Outcome {
                        url: song.url,
                        path: PathBuf::new(),
                        skipped: false,
                        skip_reason: None,
                        error: Some("Invalid output filename or extension".into()),
                    },
                ));
                continue;
            }
            let path = shared.0.directory.join(&name);
            let unique = names.insert(name.to_lowercase());
            if jobs.len() >= opts.threads {
                results.push(jobs.join_next().await.context("Missing job")??);
            }
            let shared = shared.clone();
            let direct = shared.2.is_some();
            let render = async move {
                let result = if unique {
                    shared
                        .0
                        .render(&shared.1, &song, &path, shared.2.as_ref())
                        .await
                } else {
                    Ok(true)
                };
                (
                    index,
                    Outcome {
                        url: song.url,
                        path,
                        skipped: matches!(result, Ok(true)),
                        skip_reason: matches!(result, Ok(true)).then_some(if unique {
                            "skipped (already exists)"
                        } else {
                            "skipped (duplicate output path)"
                        }),
                        error: result.err().map(|e| e.to_string()),
                    },
                )
            };
            // Direct downloads must be dropped synchronously on CLI cancellation.
            if direct {
                results.push(render.await);
            } else {
                jobs.spawn(render);
            }
        }
        while let Some(job) = jobs.join_next().await {
            results.push(job?);
        }
        results.sort_by_key(|(index, _)| *index);
        Ok(results.into_iter().map(|(_, row)| row).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
            source: dir.path().into(),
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
        let rows = job("{title}.{output-ext}")
            .run(tool.clone(), vec![dots, song.clone()])
            .await
            .unwrap();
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
        let song:Song=serde_json::from_value(serde_json::json!({"name":"Test title","isrc":"USABC1234567","artists":["Example"],"url":"https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp","explicit":false})).unwrap();
        let mut ready = song.clone();
        ready.name = "...Ready For It?".into();
        std::fs::copy(&source, dir.path().join("3n3Ppam7vgaVa1iaRUc9Lp.wav")).unwrap();
        let batch = Job {
            source: dir.path().into(),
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
        for format in ["mp3", "flac", "m4a", "ogg", "opus", "wav"] {
            let job = || Job {
                source: source.clone(),
                directory: dir.path().into(),
                opts: Options {
                    format: format.into(),
                    output: "{artist}/Record/{title}.{output-ext}".into(),
                    bitrate: "auto".into(),
                    ..Default::default()
                },
                metadata_only: false,
                cover: matches!(format, "mp3" | "flac" | "m4a").then(|| cover.clone()),
                lyrics: Some("Test annotation".into()),
            };
            let rows = job().run(tool.clone(), vec![song.clone()]).await.unwrap();
            assert_eq!(rows[0].error, None);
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
            if job().cover.is_some() {
                assert!(
                    String::from_utf8_lossy(&info.stderr).contains("attached pic"),
                    "{format}: {}",
                    String::from_utf8_lossy(&info.stderr)
                );
            }
            assert!(job().run(tool.clone(), vec![song.clone()]).await.unwrap()[0].skipped);
            let mut meta = job();
            meta.source = rows[0].path.clone();
            meta.directory = dir.path().join("tagged");
            meta.metadata_only = true;
            meta.cover = None;
            let tagged = meta.run(tool.clone(), vec![song.clone()]).await.unwrap();
            assert_eq!(tagged[0].error, None);
            let before = std::fs::read(&rows[0].path).unwrap();
            let mut bad = job();
            bad.source = dir.path().join("not-audio.txt");
            std::fs::write(&bad.source, "invalid audio").unwrap();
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
