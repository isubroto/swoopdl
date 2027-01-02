//! Explicit music settings. Reuse clap validation for both config and command-line values.
use super::{Cli, NAME, emit};
use anyhow::{Context, Result, bail, ensure};
use clap::{CommandFactory, FromArgMatches, parser::ValueSource};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    io::{Read, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, clap::Args)]
pub(super) struct Controls {
    /// Read the app's music/config.json or specify --config=PATH.
    #[arg(long,global=true,num_args=0..=1,require_equals=true,default_missing_value="@default")]
    config: Option<PathBuf>,
    /// Command diagnostics on stderr.
    #[arg(long,global=true,ignore_case=true,value_parser=["DEBUG","INFO","WARNING","WARN","ERROR","CRITICAL","NOTSET","QUIET"])]
    log_level: Option<String>,
    /// Supports %(levelname)s, %(message)s, {level} and {message}.
    #[arg(long, global = true)]
    log_format: Option<String>,
    /// Keep the plain line-oriented CLI display.
    #[arg(long, global = true)]
    simple_tui: bool,
    /// Report elapsed wall time on stderr.
    #[arg(long, global = true)]
    pub(super) profile: bool,
    #[arg(short='v',long="version",action=clap::ArgAction::Version)]
    version: Option<bool>,
}

impl Controls {
    pub fn log(&self, level: &str, message: &str) {
        let Some(min) = &self.log_level else { return };
        if !matches!(min.to_ascii_uppercase().as_str(), "DEBUG" | "NOTSET")
            && !(min.eq_ignore_ascii_case("INFO") && level == "INFO")
        {
            return;
        }
        let template = self.log_format.as_deref().unwrap_or("{level} {message}");
        eprintln!(
            "{}",
            template
                .replace("%(levelname)s", level)
                .replace("%(message)s", message)
                .replace("{level}", level)
                .replace("{message}", message)
        );
    }
}

fn default_path() -> Result<PathBuf> {
    Ok(sdl_ipc::data_dir()
        .context("No data folder")?
        .join("music/config.json"))
}

fn defaults() -> Value {
    serde_json::from_str(include_str!("music_defaults.json")).expect("bundled music defaults")
}

pub fn generate(path: Option<PathBuf>, json: bool) -> Result<()> {
    let path = match path {
        Some(path) => path,
        None => {
            let path = default_path()?;
            std::fs::create_dir_all(path.parent().context("Invalid config path")?)?;
            path
        }
    };
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().context("Invalid config path")?)?;
    serde_json::to_writer_pretty(&mut tmp, &defaults())?;
    writeln!(tmp)?;
    tmp.persist_noclobber(&path)
        .context("Cannot create config; choose a new path")?;
    if json {
        emit(json!({"config":path}));
    } else {
        println!("Created {}", path.display());
    }
    Ok(())
}

fn read(path: &Path) -> Result<Value> {
    let mut bytes = Vec::new();
    let file =
        std::fs::File::open(path).with_context(|| format!("Cannot open {}", path.display()))?;
    ensure!(file.metadata()?.is_file(), "Expected a regular config file");
    file.take(1024 * 1024 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 1024 * 1024, "Config exceeds 1 MiB");
    let value: Value = serde_json::from_slice(
        bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes),
    )
    .map_err(|e| {
        anyhow::anyhow!(
            "Invalid config JSON at line {} column {}",
            e.line(),
            e.column()
        )
    })?;
    ensure!(value.is_object(), "Expected a JSON object for music config");
    Ok(value)
}

pub fn parse(args: Vec<OsString>) -> Result<Cli> {
    let mut argv: Vec<_> = std::iter::once(OsString::from(NAME)).chain(args).collect();
    let mut command = Cli::command();
    let matches = command.try_get_matches_from_mut(&argv)?;
    let Some(music) = matches.subcommand_matches("music") else {
        return Ok(Cli::from_arg_matches(&matches)?);
    };
    let Some(config) = music.get_one::<PathBuf>("config") else {
        return Ok(Cli::from_arg_matches(&matches)?);
    };
    let (name, parsed) = music.subcommand().context("Expected music command")?;
    if matches!(
        name,
        "generate-config"
            | "download-ffmpeg"
            | "download-deno"
            | "check-for-updates"
            | "inspect"
            | "lyrics"
    ) {
        return Ok(Cli::from_arg_matches(&matches)?);
    }
    let path = if config == Path::new("@default") {
        default_path()?
    } else {
        config.clone()
    };
    let values = read(&path)?;
    let action = command
        .find_subcommand("music")
        .and_then(|m| m.find_subcommand(name))
        .context("Unknown music command")?;
    let explicit = |key: &str| {
        parsed.try_contains_id(key).is_ok()
            && parsed.value_source(key) == Some(ValueSource::CommandLine)
    };
    let schema = defaults();
    let mut extra = Vec::new();
    for (key, v) in values.as_object().unwrap() {
        if v.is_null() {
            continue;
        }
        // Never import tokens, executable paths or web-server settings from spotDL.
        if matches!(
            key.as_str(),
            "client_secret"
                | "client_id"
                | "auth_token"
                | "genius_token"
                | "genius_access_token"
                | "load_config"
                | "cookie_file"
                | "proxy"
                | "cache_path"
                | "user_auth"
                | "host"
                | "port"
                | "enable_tls"
                | "key_file"
                | "cert_file"
                | "ca_file"
                | "allowed_origins"
                | "keep_sessions"
                | "web_use_output_dir"
                | "keep_alive"
        ) {
            continue;
        }
        ensure!(schema.get(key).is_some(), "Unknown music config key {key}");
        if key == "ffmpeg" {
            ensure!(
                v == "ffmpeg" || explicit("ffmpeg"),
                "Select custom FFmpeg on the command line with --ffmpeg"
            );
            continue;
        }
        if name == "sync" && !explicit("directory") && matches!(key.as_str(), "format" | "bitrate")
        {
            continue;
        }
        if key == "output" && matches!(name, "save" | "sync") {
            continue;
        }
        if key == "audio_providers"
            && ((name == "match" && explicit("provider")) || explicit("source"))
        {
            continue;
        }
        if explicit("source")
            && matches!(
                key.as_str(),
                "search_query"
                    | "only_verified_results"
                    | "filter_results"
                    | "ffmpeg_args"
                    | "yt_dlp_args"
                    | "sponsor_block"
                    | "redownload"
            )
        {
            continue;
        }
        if (key == "skip_album_art" && explicit("cover"))
            || (key == "use_cache_file" && explicit("no_cache"))
            || (key == "no_cache" && (explicit("use_cache_file") || explicit("cache_path")))
        {
            continue;
        }
        let long = match key.as_str() {
            "audio_providers" => "audio".into(),
            "lyrics_providers" => "lyrics".into(),
            "filter_results" => "dont-filter-results".into(),
            _ => key.replace('_', "-"),
        };
        let Some(arg) = action.get_arguments().find(|a| a.get_long() == Some(&long)) else {
            continue;
        };
        if explicit(arg.get_id().as_str()) {
            continue;
        }
        if matches!(arg.get_action(), clap::ArgAction::SetTrue) {
            let enable = v
                .as_bool()
                .with_context(|| format!("Expected boolean for {key}"))?;
            if enable != (key == "filter_results") {
                extra.push(OsString::from(format!("--{long}")));
            }
            continue;
        }
        let value = match v {
            Value::String(s) => s.clone(),
            Value::Number(n) if n.is_u64() => n.to_string(),
            Value::Array(items)
                if matches!(
                    key.as_str(),
                    "audio_providers" | "lyrics_providers" | "ignore_albums" | "detect_formats"
                ) =>
            {
                if items.is_empty() {
                    continue;
                }
                items
                    .iter()
                    .map(|x| {
                        x.as_str()
                            .with_context(|| format!("Expected strings in {key}"))
                    })
                    .collect::<Result<Vec<_>>>()?
                    .join(",")
            }
            _ => bail!("Invalid value for music config key {key}"),
        };
        extra.push(OsString::from(format!("--{long}={value}")));
    }
    let pos = argv.iter().position(|s| s == "--").unwrap_or(argv.len());
    argv.splice(pos..pos, extra);
    let resolved = Cli::command()
        .try_get_matches_from(argv)
        .map_err(|error| anyhow::anyhow!("Invalid music configuration: {error}"))?;
    Ok(Cli::from_arg_matches(&resolved)?)
}

pub async fn render(
    job: sdl_tools::music::Job,
    tracks: Vec<sdl_music::Song>,
    settings: sdl_tools::music::Metadata,
    path: Option<&Path>,
) -> Result<Vec<sdl_tools::music::Outcome>> {
    let Some(exe) = path.filter(|p| *p != Path::new("ffmpeg")) else {
        return job.run_with_metadata(tracks, settings).await;
    };
    let exe = exe
        .canonicalize()
        .context("Cannot locate --ffmpeg executable")?;
    ensure!(exe.is_file(), "Expected an FFmpeg executable");
    let tool = tokio::task::spawn_blocking(move || {
        sdl_tools::chosen::ask(sdl_tools::chosen::Helper::Ffmpeg, &exe)
    })
    .await??;
    job.run_with_tool(tool, tracks, settings).await
}

pub async fn install(deno: bool, json: bool) -> Result<()> {
    let dir = sdl_tools::tools_dir().context("no data folder")?;
    let net = sdl_tools::net(sdl_engine::Proxy::System);
    let (tool, i) = if deno {
        ("deno", sdl_tools::deno::install(&dir, &net).await?)
    } else {
        (
            "ffmpeg",
            sdl_tools::ffmpeg::install_latest(&dir, &net, None).await?,
        )
    };
    if json {
        emit(json!({"tool":tool,"version":i.version,"path":i.exe}));
    } else {
        println!(
            "{tool} {} verified and installed: {}",
            i.version,
            i.exe.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cmd, Music};
    fn args(input: &[&str]) -> Vec<OsString> {
        input.iter().map(OsString::from).collect()
    }
    #[test]
    fn config_roundtrip_and_precedence() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("config.json");
        let option = format!("--config={}", path.display());
        generate(Some(path.clone()), false).unwrap();
        assert!(generate(Some(path.clone()), false).is_err());
        let mut data = read(&path).unwrap();
        for key in ["client_id", "client_secret", "genius_token", "auth_token"] {
            assert!(data.get(key).is_none());
        }
        data["format"] = json!("flac");
        data["audio_providers"] = json!(["youtube", "bandcamp"]);
        data["filter_results"] = json!(false);
        data["skip_explicit"] = json!(true);
        data["threads"] = json!(7);
        data["log_level"] = json!("DEBUG");
        data["output"] = json!("custom.{output-ext}");
        std::fs::write(&path, data.to_string()).unwrap();
        let Cmd::Music {
            action: Music::Download(job),
            controls,
            ..
        } = parse(args(&[
            "music",
            &option,
            "download",
            "in.json",
            "--threads",
            "3",
            "-o",
            "{title}.{output-ext}",
        ]))
        .unwrap()
        .cmd
        else {
            panic!()
        };
        assert_eq!(job.audio.threads, 3);
        assert_eq!(job.audio.output, "{title}.{output-ext}");
        assert_eq!(job.providers, ["youtube", "bandcamp"]);
        assert!(job.dont_filter_results && job.audio.skip_explicit);
        assert_eq!(job.audio.format.as_deref(), Some("flac"));
        assert_eq!(controls.log_level.as_deref(), Some("DEBUG"));
        let Cmd::Music {
            action: Music::Download(job),
            ..
        } = parse(args(&[
            "music", "download", "in.json", &option, "--audio", "piped",
        ]))
        .unwrap()
        .cmd
        else {
            panic!()
        };
        assert_eq!(job.providers, ["piped"]);
        let Cmd::Music {
            action: Music::Download(job),
            ..
        } = parse(args(&["music", "download", "in.json"])).unwrap().cmd
        else {
            panic!()
        };
        assert_eq!(job.providers, ["youtube-music"]);
        assert_eq!(job.audio.threads, 4);
        assert!(!job.audio.skip_explicit);
        assert!(
            parse(args(&[
                "music", "download", "in.json", "--source", "own", &option
            ]))
            .is_ok()
        );
        assert!(
            parse(args(&[
                "music",
                "save",
                "in.json",
                "--output",
                "cat.spotdl",
                &option
            ]))
            .is_ok()
        );
    }
    #[test]
    fn invalid_or_unsafe_settings() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("config.json");
        let option = format!("--config={}", path.display());
        for data in [
            "[]",
            "{",
            r#"{"sync_delete":true}"#,
            r#"{"ffmpeg":"unknown.exe"}"#,
            r#"{"threads":"abc"}"#,
            r#"{"format":"exe"}"#,
        ] {
            std::fs::write(&path, data).unwrap();
            assert!(
                parse(args(&["music", "download", "in.json", &option])).is_err(),
                "{data}"
            );
        }
        std::fs::write(&path,r#"{"client_secret":"private","auth_token":"private","genius_token":"private","port":9000}"#).unwrap();
        assert!(parse(args(&["music", "download", "in.json", &option])).is_ok());
    }
    #[test]
    fn updates_use_host_only_when_requested() {
        use std::process::ExitCode;
        let answer = crate::main_with_updates(
            args(&["music", "--check-for-updates", "--json"]),
            None,
            || async { Ok(Some("4.0".into())) },
        );
        assert_eq!(answer, ExitCode::SUCCESS);
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("new.json");
        let answer = crate::main_with_updates(
            args(&["music", "--generate-config", file.to_str().unwrap()]),
            None,
            || async { panic!("unexpected release request") },
        );
        assert_eq!(answer, ExitCode::SUCCESS);
        assert_eq!(read(&file).unwrap(), defaults());
    }
    #[test]
    fn tool_flags() {
        for flag in [
            "--download-deno",
            "--download-ffmpeg",
            "--check-for-updates",
            "--generate-config",
        ] {
            parse(args(&["music", flag])).unwrap();
        }
        for flag in ["-v", "--version"] {
            let err = parse(args(&["music", flag])).err().unwrap();
            assert_eq!(
                err.downcast_ref::<clap::Error>().unwrap().kind(),
                clap::error::ErrorKind::DisplayVersion
            );
        }
        let Cmd::Music { controls, .. } = parse(args(&[
            "music",
            "url",
            "in.json",
            "--simple-tui",
            "--log-format",
            "%(levelname)s %(message)s",
            "--profile",
            "--log-level",
            "debug",
        ]))
        .unwrap()
        .cmd
        else {
            panic!()
        };
        assert!(controls.profile && controls.simple_tui);
        assert_eq!(
            controls.log_format.as_deref(),
            Some("%(levelname)s %(message)s")
        );
    }
}
