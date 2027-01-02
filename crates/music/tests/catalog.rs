use sdl_music::{archive, catalog, save, sync};
use std::fs;

const INPUT: &str = r#"[{"name":"夜","artists":["A","B"],"explicit":false,"url":"https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp","album_artist":"C","duration":123,"custom":{"retained":true}},{"name":"Second","artists":[],"explicit":true,"url":"https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lq"}]"#;

#[tokio::test]
async fn spotify_catalog_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.json");
    fs::write(&input, INPUT).unwrap();
    let all = catalog::load(input.to_str().unwrap(), false).await.unwrap();
    let clean = catalog::load(input.to_str().unwrap(), true).await.unwrap();
    assert_eq!(clean, all[..1]);
    assert_eq!(sync::additions(&clean, &all), vec![&all[1]]);
    let list = dir.path().join("saved.spotdl");
    save(&list, &all).unwrap();
    let rows = catalog::read(&list).unwrap();
    assert_eq!(rows[0].fields["custom"]["retained"], true);
    assert_eq!(rows[0].fields["artist"], "A");
    assert_eq!(rows[0].fields["song_id"], "3n3Ppam7vgaVa1iaRUc9Lp");
    let snapshot = dir.path().join("sync.spotdl");
    catalog::snapshot(&snapshot, &format!("{}?si=private", all[0].url), &all).unwrap();
    assert!(!fs::read_to_string(&snapshot).unwrap().contains("private"));
    assert_eq!(catalog::read(&snapshot).unwrap(), rows);
    assert!(catalog::snapshot(&snapshot, &all[0].url, &clean).is_err());
    assert_eq!(catalog::read(&snapshot).unwrap(), rows);
    let m3u = dir.path().join("links.m3u");
    save(&m3u, &all).unwrap();
    let text = fs::read_to_string(m3u).unwrap();
    assert!(text.contains("#EXTINF:123,C - 夜\n"));
    assert!(text.contains("#EXTINF:-1,Second\n"));
}

#[test]
fn spotdl_reference_song_roundtrip() {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/reference.json")).unwrap();
    let songs = serde_json::json!([fixture["song"]]);
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("python.spotdl");
    let output = dir.path().join("rust.spotdl");
    fs::write(&input, serde_json::to_vec(&songs).unwrap()).unwrap();
    save(&output, &catalog::read(&input).unwrap()).unwrap();
    let exported: serde_json::Value = serde_json::from_slice(&fs::read(output).unwrap()).unwrap();
    assert_eq!(exported, songs);
}

#[test]
fn spotify_archive_keeps_duplicates_and_old_data() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.json");
    fs::write(&input, INPUT).unwrap();
    let rows = catalog::read(&input).unwrap();
    let archive = dir.path().join("archive.txt");
    let mut batch = [rows.clone(), rows.clone()].concat();
    archive::filter(&archive, &mut batch).unwrap();
    assert_eq!(batch.len(), 4);
    fs::write(&archive, format!(" {} ", rows[0].url)).unwrap();
    archive::filter(&archive, &mut batch).unwrap();
    assert_eq!(batch, vec![rows[1].clone(), rows[1].clone()]);
    archive::record(&archive, &batch).unwrap();
    archive::record(&archive, &batch).unwrap();
    assert_eq!(
        fs::read_to_string(&archive).unwrap(),
        format!(" {} \n{}\n", rows[0].url, rows[1].url)
    );
    archive::filter(&archive, &mut batch).unwrap();
    assert!(batch.is_empty());
    assert!(archive::record(&input, &rows).is_err());
    assert_eq!(fs::read_to_string(&input).unwrap(), INPUT);
}

#[test]
fn spotify_rejects_bad_catalog_and_discards_partial_output() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.spotdl");
    for invalid in ["[", "{}", r#"{"type":"sync","query":[]}"#] {
        fs::write(&input, invalid).unwrap();
        assert!(catalog::read(&input).is_err());
    }
    fs::write(&input, INPUT).unwrap();
    let mut rows = catalog::read(&input).unwrap();
    rows[1].url.push_str("\nfile:///bad");
    for name in ["new.m3u8", "new.spotdl"] {
        let path = dir.path().join(name);
        assert!(save(&path, &rows).is_err());
        assert!(!path.exists());
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}
