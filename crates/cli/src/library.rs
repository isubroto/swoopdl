use super::{AudioArgs, LibrarySearch};
use anyhow::{Context, Result, ensure};
use sdl_music::Song;
use std::{io::Write, path::Path};

impl LibrarySearch {
    pub(super) fn provider(&self) -> sdl_tools::music::Provider {
        sdl_tools::music::Provider {
            audio: self.audio.clone(),
            search_query: self.search_query.clone(),
            only_verified_results: self.only_verified_results,
            options: Default::default(),
            ffmpeg_args: String::new(),
        }
    }
    pub(super) async fn link(&self, song: &Song) -> Result<String> {
        if let Some(raw) = song
            .fields
            .get("download_url")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let u = url::Url::parse(raw)?;
            ensure!(
                matches!(u.scheme(), "http" | "https")
                    && u.has_host()
                    && u.username().is_empty()
                    && u.password().is_none()
                    && !raw.contains(['\r', '\n']),
                "Invalid saved audio URL"
            );
            return Ok(raw.into());
        }
        let opts = sdl_music::matching::SearchOptions {
            search_query: self.search_query.as_deref(),
            only_verified_results: self.only_verified_results,
            dont_filter_results: self.dont_filter_results,
        };
        Ok(sdl_tools::music::find(song, &self.audio, &opts)
            .await?
            .context("No matching track")?
            .url)
    }
}

pub(super) fn outputs(args: &mut AudioArgs, tracks: &[Song]) -> Result<()> {
    if let Some(path) = &mut args.m3u
        && path == Path::new("{list-name}.m3u8")
    {
        let name = tracks
            .first()
            .and_then(|s| s.fields.get("list_name")?.as_str())
            .map(sdl_music::text::sanitize)
            .unwrap_or_default();
        let stem = name.trim_matches(['.', ' ']);
        *path = args.directory.join(format!(
            "{}.m3u8",
            if stem.is_empty() { "playlist" } else { stem }
        ));
    }
    if let Some(p) = &args.save_file {
        ensure!(
            p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("spotdl")),
            "--save-file requires a .spotdl filename"
        );
    }
    let mut seen = std::collections::HashSet::new();
    for p in [&args.archive, &args.m3u, &args.save_errors, &args.save_file]
        .into_iter()
        .flatten()
    {
        ensure!(
            seen.insert(std::path::absolute(p)?),
            "Output files must differ"
        );
        if Some(p) != args.archive.as_ref() {
            ensure!(!p.try_exists()?, "Output already exists: {}", p.display());
        }
    }
    Ok(())
}
pub(super) fn errors(rows: &[String], print: bool, path: Option<&Path>) -> Result<()> {
    if print {
        for row in rows {
            eprintln!("{row}");
        }
    }
    if let Some(path) = path {
        let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
        for row in rows {
            writeln!(file, "{}", row.replace(['\n', '\r'], " "))?;
        }
        file.persist_noclobber(path)?;
    }
    Ok(())
}

pub(super) fn local_format(dir: &Path) -> Result<Option<String>> {
    let mut formats = std::collections::HashSet::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        if let Some(ext) = entry
            .path()
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            && matches!(
                ext.as_str(),
                "mp3" | "m4a" | "wav" | "flac" | "ogg" | "opus"
            )
        {
            formats.insert(ext);
        }
    }
    ensure!(
        formats.len() <= 1,
        "Set --format for mixed metadata batches"
    );
    Ok(formats.into_iter().next())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cli, Cmd, Music};
    use clap::Parser;
    #[test]
    fn file_and_error_options() {
        let Cmd::Music {
            action: Music::Download(job),
            ..
        } = Cli::try_parse_from([
            "sdl",
            "music",
            "download",
            "input.json",
            "--detect-formats",
            "--scan-for-songs",
            "--respect-skip-file",
            "--create-skip-file",
            "--max-filename-length",
            "70",
            "--restrict",
            "ascii",
            "--save-file",
            "out.spotdl",
            "--add-unavailable",
            "--print-errors",
            "--save-errors",
            "errors.txt",
            "--m3u",
        ])
        .unwrap()
        .cmd
        else {
            panic!()
        };
        let mut a = job.audio;
        assert!(a.scan_for_songs && a.create_skip_file && a.respect_skip_file);
        assert!(a.add_unavailable && a.print_errors && a.save_errors.is_some());
        assert_eq!(a.max_filename_length, 70);
        assert_eq!(a.restrict, "ascii");
        assert_eq!(a.detect_formats.len(), 6);
        let d = tempfile::tempdir().unwrap();
        a.directory = d.path().to_owned();
        a.save_file = Some(d.path().join("out.spotdl"));
        a.save_errors = Some(d.path().join("errors.txt"));
        outputs(&mut a, &[]).unwrap();
        assert_eq!(a.m3u.unwrap(), d.path().join("playlist.m3u8"));
        let log = a.save_errors.unwrap();
        errors(&["failed\none".into()], true, Some(&log)).unwrap();
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "failed one\n");
        assert!(errors(&[], false, Some(&log)).is_err());
    }
    #[test]
    fn meta_redownload_and_restrict_modes() {
        for mode in ["strict", "none", "ascii"] {
            assert!(
                Cli::try_parse_from([
                    "sdl",
                    "music",
                    "meta",
                    "input.spotdl",
                    "--redownload",
                    "--format",
                    "flac",
                    "--restrict",
                    mode
                ])
                .is_ok()
            );
        }
        assert!(Cli::try_parse_from(["sdl", "music", "meta", "input.json"]).is_err());
        assert!(
            Cli::try_parse_from([
                "sdl",
                "music",
                "sync",
                "saved",
                "-o",
                "out.spotdl",
                "--sync-delete",
                "--sync-without-deleting",
                "--previous",
                "prev.json",
                "--directory",
                "."
            ])
            .is_err()
        );
    }
    #[tokio::test]
    async fn audio_url_preload() {
        let mut song:Song=serde_json::from_value(serde_json::json!({"url":"https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp","name":"Test","artists":["A"],"explicit":false,"download_url":"https://example.org/track.wav"})).unwrap();
        let Cmd::Music {
            action: Music::Save {
                preload, search, ..
            },
            ..
        } = Cli::try_parse_from([
            "sdl",
            "music",
            "save",
            "input.json",
            "--preload",
            "--output",
            "list.spotdl",
        ])
        .unwrap()
        .cmd
        else {
            panic!()
        };
        assert!(preload);
        assert_eq!(
            search.link(&song).await.unwrap(),
            "https://example.org/track.wav"
        );
        song.fields
            .insert("download_url".into(), "file:///secret".into());
        assert!(search.link(&song).await.is_err());
    }
}
