use std::process::ExitCode;

#[test]
fn spotify_local_provider_commands() {
    let dir = tempfile::tempdir().unwrap();
    for (command, provider, source) in [
        (
            "inspect",
            "youtube",
            r#"{"entries":[{"id":"abc","title":"Sample"}]}"#,
        ),
        ("lyrics", "genius", "<div class='lyrics'>Sample</div>"),
    ] {
        let file = dir.path().join(provider);
        std::fs::write(&file, source).unwrap();
        let run = || {
            sdl_cli::main(vec![
                "music".into(),
                command.into(),
                provider.into(),
                file.clone().into_os_string(),
                "--json".into(),
            ])
        };
        assert_eq!(run(), ExitCode::SUCCESS);
        std::fs::write(&file, "malformed").unwrap();
        assert_eq!(run(), ExitCode::FAILURE);
    }
}

#[test]
fn spotify_offline_cli_archive_and_export() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    let input = path("input.json");
    let output = path("catalog.spotdl");
    let archive = path("urls.txt");
    let url = "https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp";
    let track = serde_json::json!({"name":"Test","artists":["One"],"explicit":false,"url":url});
    std::fs::write(&input, serde_json::json!([track]).to_string()).unwrap();
    let export = || {
        sdl_cli::main(vec![
            "music".into(),
            "save".into(),
            input.clone().into_os_string(),
            "--save-file".into(),
            output.clone().into_os_string(),
            "--archive".into(),
            archive.clone().into_os_string(),
            "--json".into(),
        ])
    };
    std::fs::write(&output, "original").unwrap();
    assert_eq!(export(), ExitCode::FAILURE);
    assert!(!archive.exists());
    assert_eq!(std::fs::read_to_string(&output).unwrap(), "original");
    std::fs::remove_file(&output).unwrap();
    assert_eq!(export(), ExitCode::SUCCESS);
    assert_eq!(
        std::fs::read_to_string(&archive).unwrap(),
        format!("{url}\n")
    );
    assert_eq!(export(), ExitCode::SUCCESS);
    let rows = sdl_music::catalog::read(&output).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].url, url);
    assert_eq!(
        sdl_cli::main(vec![
            "music".into(),
            "url".into(),
            output.into_os_string(),
            "--spotify-only".into()
        ]),
        ExitCode::SUCCESS
    );
}

#[test]
fn spotify_offline_match() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("track.json");
    let page = dir.path().join("results.json");
    std::fs::write(&input,r#"[{"name":"Test","artists":["Artist"],"duration":100,"explicit":false,"url":"https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp"}]"#).unwrap();
    std::fs::write(&page,r#"[{"title":"Test","artists":[{"name":"Artist"}],"duration_seconds":100,"videoId":"1","resultType":"song"}]"#).unwrap();
    assert_eq!(
        sdl_cli::main(vec![
            "music".into(),
            "match".into(),
            input.into_os_string(),
            "youtube-music".into(),
            page.into_os_string(),
            "--only-verified-results".into(),
            "--json".into()
        ]),
        ExitCode::SUCCESS
    );
}
