use std::process::ExitCode;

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
        sdl_cli::main(vec!["music".into(), "url".into(), output.into_os_string()]),
        ExitCode::SUCCESS
    );
}
