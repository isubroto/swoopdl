//! End-to-end library checks use an isolated app directory and generated silence.
use serde_json::json;
use std::{fs, process::ExitCode};

fn run(args: &[&str]) -> ExitCode {
    sdl_cli::main(
        std::iter::once("music")
            .chain(args.iter().copied())
            .map(Into::into)
            .collect(),
    )
}

#[test]
#[ignore = "requires installed FFmpeg, generated silence only"]
fn sync_owned_audio_and_library_files() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let tool = sdl_tools::ffmpeg::installed(&sdl_tools::tools_dir().unwrap()).unwrap();
    let app = dir.join("app");
    let ff = app.join("tools/ffmpeg");
    fs::create_dir_all(&ff)?;
    fs::write(
        ff.join("current.json"),
        serde_json::to_vec(&json!({"version":tool.version,"exe":tool.exe}))?,
    )?;
    sdl_ipc::set_data_dir(app);
    let source = dir.join("source");
    let output = dir.join("audio");
    fs::create_dir(&source)?;
    let id = "3n3Ppam7vgaVa1iaRUc9Lp";
    let mut cmd = std::process::Command::new(&tool.exe);
    cmd.args(["-f", "lavfi", "-i", "anullsrc", "-t", "0.4"])
        .arg(source.join(format!("{id}.wav")));
    sdl_tools::proc::output(cmd, "ffmpeg", std::time::Duration::from_secs(10))?;
    let url = format!("https://open.spotify.com/track/{id}");
    let track = |name: &str| json!({"name":name,"artists":["Test"],"explicit":false,"url":url,"lyrics":"[00:00.00]Test annotation","download_url":"https://example.org/test.wav"});
    let input = dir.join("catalog.json");
    fs::write(&input, json!([track("First")]).to_string())?;
    let path = |s: &str| dir.join(s).to_str().unwrap().to_owned();
    let src = path("source");
    let out = path("audio");
    let input = input.to_str().unwrap();
    let ok = ExitCode::SUCCESS;
    assert_eq!(run(&["--generate-config"]), ok);
    assert_eq!(run(&["--generate-config"]), ExitCode::FAILURE);
    let config = sdl_ipc::data_dir().unwrap().join("music/config.json");
    let mut settings: serde_json::Value = serde_json::from_slice(&fs::read(&config)?)?;
    settings["format"] = json!("flac");
    settings["output"] = json!("{title}.{output-ext}");
    fs::write(&config, serde_json::to_vec(&settings)?)?;
    assert_eq!(
        run(&[
            "convert",
            input,
            "--config",
            "--source",
            &src,
            "--directory",
            &path("custom"),
            "--ffmpeg",
            tool.exe.to_str().unwrap(),
            "--profile",
            "--log-level",
            "INFO"
        ]),
        ok
    );
    assert!(dir.join("custom/First.flac").is_file());
    assert_eq!(
        sdl_tools::ffmpeg::installed(&sdl_tools::tools_dir().unwrap())
            .unwrap()
            .exe,
        tool.exe
    );
    assert_eq!(
        run(&[
            "save",
            input,
            "--preload",
            "--save-file",
            &path("preload.spotdl")
        ]),
        ok
    );
    assert_eq!(run(&["url", &path("preload.spotdl")]), ok);
    assert_eq!(
        run(&[
            "sync",
            input,
            "--source",
            &src,
            "--directory",
            &out,
            "--output",
            &path("one.spotdl"),
            "--generate-lrc"
        ]),
        ok
    );
    assert!(output.join("Test - First.mp3").is_file());
    assert!(output.join("Test - First.lrc").is_file());
    fs::write(input, json!([track("Second")]).to_string())?;
    assert_eq!(
        run(&[
            "sync",
            input,
            "--previous",
            &path("one.spotdl"),
            "--directory",
            &out,
            "--output",
            &path("two.spotdl"),
            "--sync-rename",
            "--sync-remove-lrc"
        ]),
        ok
    );
    assert!(!output.join("Test - First.mp3").exists());
    assert!(output.join("Test - Second.mp3").is_file());
    assert!(output.join("Test - Second.lrc").is_file());
    assert_eq!(
        run(&[
            "convert",
            input,
            "--source",
            &src,
            "--directory",
            &out,
            "--format",
            "flac",
            "--detect-formats",
            "mp3",
            "--m3u"
        ]),
        ok
    );
    assert!(fs::read_to_string(output.join("playlist.m3u8"))?.contains("Second.mp3"));
    assert!(!output.join("Test - Second.flac").exists());
    fs::write(input, json!([track("Moved")]).to_string())?;
    assert_eq!(
        run(&[
            "convert",
            input,
            "--source",
            &src,
            "--directory",
            &out,
            "--scan-for-songs",
            "--m3u",
            &path("detected.m3u8")
        ]),
        ok
    );
    assert!(fs::read_to_string(path("detected.m3u8"))?.contains("Second.mp3"));
    assert_eq!(
        run(&[
            "convert",
            input,
            "--source",
            &src,
            "--directory",
            &out,
            "--create-skip-file",
            "--save-file",
            &path("saved.spotdl")
        ]),
        ok
    );
    assert!(output.join("Test - Moved.mp3.skip").is_file());
    fs::remove_file(output.join("Test - Moved.mp3"))?;
    assert_eq!(
        run(&[
            "convert",
            input,
            "--source",
            &src,
            "--directory",
            &out,
            "--respect-skip-file"
        ]),
        ok
    );
    assert!(!output.join("Test - Moved.mp3").exists());
    assert_eq!(sdl_tools::music::tagged_urls(&output)?, [url.as_str()]);
    assert_eq!(
        sdl_tools::music::tagged_urls(&output.join("Test - Second.mp3"))?,
        [format!("https://open.spotify.com/track/{id}")]
    );
    fs::write(input, "[]")?;
    fs::write(output.join("unknown.mp3"), "untouched")?;
    assert_eq!(
        run(&[
            "sync",
            input,
            "--previous",
            &path("two.spotdl"),
            "--directory",
            &out,
            "--output",
            &path("three.spotdl"),
            "--sync-delete",
            "--sync-remove-lrc"
        ]),
        ok
    );
    assert!(!output.join("Test - Second.mp3").exists());
    assert!(!output.join("Test - Second.lrc").exists());
    assert_eq!(fs::read_to_string(output.join("unknown.mp3"))?, "untouched");
    let mut missing = track("Missing");
    missing["url"] = "https://open.spotify.com/track/0000000000000000000000".into();
    fs::write(input, json!([missing]).to_string())?;
    assert_eq!(
        run(&[
            "convert",
            input,
            "--source",
            &src,
            "--directory",
            &out,
            "--save-errors",
            &path("errors.txt"),
            "--print-errors",
            "--archive",
            &path("archive.txt"),
            "--m3u",
            &path("missing.m3u"),
            "--add-unavailable"
        ]),
        ExitCode::FAILURE
    );
    assert!(fs::read_to_string(path("errors.txt"))?.contains("No local audio"));
    assert!(fs::read_to_string(path("missing.m3u"))?.contains("Missing.mp3"));
    assert!(fs::read_to_string(path("archive.txt"))?.contains("0000000000000000000000"));
    Ok(())
}

#[test]
fn sync_provider_failure_preserves_previous_snapshot() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let file = |name: &str| tmp.path().join(name).to_str().unwrap().to_owned();
    let old = json!({"name":"Old","artists":["Test"],"explicit":false,"url":"https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp"});
    let new = json!({"name":"New","artists":["Test"],"explicit":false,"url":"https://open.spotify.com/track/0000000000000000000000"});
    fs::write(file("current.json"), json!([old]).to_string())?;
    assert_eq!(
        run(&["sync", &file("current.json"), "--output", &file("a.spotdl")]),
        ExitCode::SUCCESS
    );
    let previous = fs::read(file("a.spotdl"))?;
    fs::write(file("current.json"), json!([old, new]).to_string())?;
    assert_eq!(
        run(&[
            "sync",
            &file("current.json"),
            "--previous",
            &file("a.spotdl"),
            "--directory",
            &file("out"),
            "--output",
            &file("b.spotdl"),
            "--ffmpeg",
            &file("missing.exe")
        ]),
        ExitCode::FAILURE
    );
    assert_eq!(fs::read(file("a.spotdl"))?, previous);
    assert!(!tmp.path().join("b.spotdl").exists());
    Ok(())
}
