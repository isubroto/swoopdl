use serde_json::json;
use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    process::{Command, ExitCode},
};

#[test]
#[ignore = "requires installed FFmpeg and yt-dlp, serves generated silence on loopback"]
fn sync_downloads_only_additions_and_tracks_ownership() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let tools = sdl_tools::tools_dir().unwrap();
    let ff = sdl_tools::ffmpeg::installed(&tools).unwrap();
    let yt = sdl_tools::installed(&tools).unwrap();
    for (name, tool) in [("ffmpeg", &ff), ("yt-dlp", &yt)] {
        let folder = dir.join("tools").join(name);
        fs::create_dir_all(&folder)?;
        fs::write(
            folder.join("current.json"),
            json!({"version":tool.version,"exe":tool.exe}).to_string(),
        )?;
    }
    sdl_ipc::set_data_dir(dir.to_owned());
    let wav = dir.join("test.wav");
    let mut cmd = Command::new(&ff.exe);
    cmd.args(["-f", "lavfi", "-i", "anullsrc", "-t", "0.4"])
        .arg(&wav);
    sdl_tools::proc::output(cmd, "ffmpeg", std::time::Duration::from_secs(10))?;
    let data = fs::read(wav)?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut buf = [0; 4096];
            if let Ok(n) = stream.read(&mut buf)
                && n > 0
            {
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    data.len()
                );
                let _ = stream.write_all(&data);
            }
        }
    });
    let file = |name: &str| dir.join(name).to_str().unwrap().to_owned();
    let input = file("current.json");
    let out = file("out");
    let run = |args: &[&str]| {
        sdl_cli::main(
            ["music", "sync", &input]
                .into_iter()
                .chain(args.iter().copied())
                .map(Into::into)
                .collect(),
        )
    };
    let old = json!({"name":"Old","artists":["Test"],"explicit":false,"url":"https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp","download_url":"invalid"});
    let mut new = json!({"name":"New","artists":["Test"],"explicit":false,"url":"https://open.spotify.com/track/0000000000000000000000","download_url":format!("http://{addr}/test.wav")});
    fs::write(&input, json!([old]).to_string())?;
    assert_eq!(run(&["--output", &file("a.spotdl")]), ExitCode::SUCCESS);
    let previous = fs::read(file("a.spotdl"))?;
    let mut broken = new.clone();
    broken["download_url"] = "invalid".into();
    fs::write(&input, json!([old, broken]).to_string())?;
    assert_eq!(
        run(&[
            "--previous",
            &file("a.spotdl"),
            "--output",
            &file("b.spotdl"),
            "--directory",
            &out
        ]),
        ExitCode::FAILURE
    );
    assert_eq!(fs::read(file("a.spotdl"))?, previous);
    assert!(!dir.join("b.spotdl").exists());
    fs::write(&input, json!([old, new]).to_string())?;
    fs::write(file("lines.lrc"), "[00:00.00]Test")?;
    assert_eq!(
        run(&[
            "--previous",
            &file("a.spotdl"),
            "--output",
            &file("b.spotdl"),
            "--directory",
            &out,
            "--format",
            "flac",
            "--lyrics",
            &file("lines.lrc"),
            "--generate-lrc"
        ]),
        ExitCode::SUCCESS
    );
    assert!(!dir.join("out/Test - Old.flac").exists());
    assert!(dir.join("out/Test - New.flac").is_file());
    assert!(dir.join("out/Test - New.lrc").is_file());
    new["name"] = "Renamed".into();
    fs::write(&input, json!([old, new]).to_string())?;
    assert_eq!(
        run(&[
            "--previous",
            &file("b.spotdl"),
            "--output",
            &file("c.spotdl"),
            "--directory",
            &out,
            "--sync-rename",
            "--sync-remove-lrc"
        ]),
        ExitCode::SUCCESS
    );
    assert!(dir.join("out/Test - Renamed.flac").is_file());
    assert!(dir.join("out/Test - Renamed.lrc").is_file());
    fs::write(&input, json!([old]).to_string())?;
    assert_eq!(
        run(&[
            "--previous",
            &file("c.spotdl"),
            "--output",
            &file("d.spotdl"),
            "--directory",
            &out,
            "--sync-delete",
            "--sync-remove-lrc"
        ]),
        ExitCode::SUCCESS
    );
    assert_eq!(fs::read_dir(out)?.count(), 0);
    Ok(())
}
