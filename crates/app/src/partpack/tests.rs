//! Filesystem and network regression tests for Swoopdl's portable format.
use super::*;
use sdl_engine::{Destination, Download, Options, Request, planner::SavedSegment};
use sdl_labserver::{Config, Faults, LabServer, content};
use std::{fs, time::Duration};

fn fixture(dir: &Path, size: u64) -> Source {
    let dest = dir.join("source.bin");
    let url = Url::parse("https://user:secret@example.org/data").unwrap();
    let mut s = ResumeState::new(
        url.clone(),
        url.clone(),
        dest.clone(),
        size,
        Default::default(),
    );
    s.segments = vec![
        SavedSegment {
            start: 0,
            cursor: 3,
            end: size - 8,
        },
        SavedSegment {
            start: size - 8,
            cursor: size - 5,
            end: size,
        },
    ];
    let mut part = File::create_new(part_path(&dest)).unwrap();
    s.prepare_part(&part).unwrap();
    part.write_all(b"abc").unwrap();
    part.seek(SeekFrom::Start(size - 8)).unwrap();
    part.write_all(b"xyz").unwrap();
    s.write(&state_path(&dest)).unwrap();
    Source {
        torrent: None,
        session: Session::default(),
        dest,
        url,
        referer: Some("https://user:secret@example.org/page".into()),
        description: "notes".into(),
    }
}

#[test]
fn sparse_ranges_past_four_gib_and_privacy() {
    let dir = tempfile::tempdir().unwrap();
    let size = (5u64 << 30) + 77;
    let src = fixture(dir.path(), size);
    let pack = dir.path().join("portable.sdlpart");
    export(&src, false, &pack, &Copying::default()).unwrap();
    assert!(pack.metadata().unwrap().len() < 2048);
    let inc = read(&pack).unwrap();
    assert!(inc.manifest.description.is_empty() && inc.manifest.referer.is_none());
    assert_eq!(inc.manifest.resume.url.as_str(), "https://example.org/data");
    assert_eq!(inc.manifest.resume.dest, Path::new("source.bin"));
    let dest = dir.path().join("restored.bin");
    let mut rows = Vec::new();
    stage(inc, dest.clone(), &Copying::default())
        .unwrap()
        .commit(3, &mut rows, |_| Ok(()))
        .unwrap();
    assert_eq!(rows[0].downloaded, 6);
    assert_eq!(rows[0].status, Status::Stopped);
    assert!(rows[0].owns_resume_state());
    let mut file = File::open(part_path(&dest)).unwrap();
    assert_eq!(file.metadata().unwrap().len(), size);
    let mut b = [0; 4];
    file.read_exact(&mut b).unwrap();
    assert_eq!(&b, b"abc\0");
    file.seek(SeekFrom::Start(size - 8)).unwrap();
    file.read_exact(&mut b).unwrap();
    assert_eq!(&b, b"xyz\0");
}

#[test]
fn no_clobber_even_on_race_or_failed_list_save() {
    let dir = tempfile::tempdir().unwrap();
    let src = fixture(dir.path(), 32);
    let pack = dir.path().join("package");
    let dest = dir.path().join("target");
    let c = Copying::default();
    export(&src, true, &pack, &c).unwrap();
    let original = fs::read(&pack).unwrap();
    assert!(export(&src, false, &pack, &c).is_err());
    assert_eq!(fs::read(&pack).unwrap(), original);
    let mut rows = vec![];
    let prepare = || stage(read(&pack).unwrap(), dest.clone(), &c);
    for path in [&dest, &part_path(&dest), &state_path(&dest)] {
        let staged = prepare().unwrap();
        fs::write(path, b"mine").unwrap();
        assert!(staged.commit(1, &mut rows, |_| panic!()).is_err());
        assert!(prepare().is_err());
        assert_eq!(fs::read(path).unwrap(), b"mine");
        fs::remove_file(path).unwrap();
    }
    assert!(
        prepare()
            .unwrap()
            .commit(1, &mut rows, |_| Err(io::Error::other("disk full")))
            .is_err()
    );
    assert!(rows.is_empty() && !has_files(&dest));
    prepare().unwrap().commit(1, &mut rows, |_| Ok(())).unwrap();
    assert_eq!(rows[0].description, "notes");
    assert_eq!(
        rows[0].context.referer.as_deref(),
        Some("https://example.org/page")
    );
    assert!(part_path(&src.dest).exists());
}

#[test]
fn refuses_malformed_versions_paths_ranges_and_urls() {
    let dir = tempfile::tempdir().unwrap();
    let src = fixture(dir.path(), 32);
    let pack = dir.path().join("pack");
    export(&src, false, &pack, &Copying::default()).unwrap();
    let mut m = read(&pack).unwrap().manifest;
    for bad in [
        "../evil",
        "C:\\evil",
        "NUL.txt",
        "name:stream",
        "..",
        "CON .txt",
        "/abs",
    ] {
        m.resume.dest = bad.into();
        assert!(m.validate().is_err(), "{bad}");
    }
    m.resume.dest = "ok".into();
    m.resume.version += 1;
    assert!(m.validate().is_err());
    m.resume.version -= 1;
    for bad in [
        "file:///etc/hosts",
        "https://u:p@example.org",
        "javascript:alert(1)",
    ] {
        m.resume.final_url = Url::parse(bad).unwrap();
        assert!(m.validate().is_err());
    }
    m.resume.final_url = m.resume.url.clone();
    assert!(m.validate().is_ok());
    for start in [0, 23, 25, u64::MAX] {
        m.resume.segments[1].start = start;
        assert!(m.validate().is_err());
    }
    m.resume.segments[1].start = 24;
    m.resume.segments[0].cursor = u64::MAX;
    assert!(m.validate().is_err());
}

#[test]
fn cancelled_truncated_and_corrupt_leave_no_output() {
    let dir = tempfile::tempdir().unwrap();
    let src = fixture(dir.path(), 32);
    let pack = dir.path().join("pack");
    let dest = dir.path().join("dest");
    let c = Copying::default();
    c.stop.store(true, Ordering::Relaxed);
    assert!(export(&src, false, &pack, &c).is_err());
    assert!(!pack.exists());
    export(&src, false, &pack, &Copying::default()).unwrap();
    assert!(stage(read(&pack).unwrap(), dest.clone(), &c).is_err());
    let original = fs::read(&pack).unwrap();
    for len in [0, 11, original.len() - 1] {
        fs::write(&pack, &original[..len]).unwrap();
        assert!(read(&pack).is_err());
    }
    for offset in [7, 11, original.len() - 33, original.len() - 1] {
        let mut bad = original.clone();
        bad[offset] ^= 0xff;
        fs::write(&pack, bad).unwrap();
        assert!(
            read(&pack)
                .and_then(|inc| stage(inc, dest.clone(), &Copying::default()))
                .is_err()
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
    }
    fs::remove_file(part_path(&src.dest)).unwrap();
    assert!(export(&src, false, &dest, &Copying::default()).is_err());
    assert!(!dest.exists());
}

async fn pause(url: &Url, dir: &Path) -> PathBuf {
    let dl = Download::start(
        Request {
            url: url.clone(),
            headers: Default::default(),
            dest: Destination::Dir(dir.to_owned()),
        },
        Options::default(),
    );
    let path = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let snap = dl.snapshot();
            if let Some(file) = snap.file.filter(|_| snap.downloaded >= 1 << 20) {
                break file;
            }
        }
    })
    .await
    .unwrap();
    dl.cancel();
    assert!(matches!(dl.wait().await, Err(sdl_engine::Error::Cancelled)));
    path
}

#[tokio::test]
async fn interrupted_http_moves_between_folders_and_resumes_with_ranges() {
    let server = LabServer::start(Config {
        faults: Faults {
            rate: Some(1 << 20),
            stall_at: Some(4 << 20),
            ..Default::default()
        },
        ..Default::default()
    })
    .await
    .unwrap();
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let url: Url = server.url("/gen/8M/file.bin?seed=7").parse().unwrap();
    let path = pause(&url, old.path()).await;
    server.set_faults(Faults::default());
    tokio::time::timeout(Duration::from_secs(20), server.settled())
        .await
        .unwrap();
    server.clear_log();
    let saved = ResumeState::load(&state_path(&path)).unwrap();
    let mut row = Item::new(1, url, path, Category::of("file.bin"));
    row.status = Status::Stopped;
    row.downloaded = saved.downloaded();
    assert!(exportable(&row));
    row.context.private = true;
    assert!(!exportable(&row));
    row.context.private = false;
    let pack = new.path().join("test.sdlpart");
    export(&Source::of(&row), false, &pack, &Copying::default()).unwrap();
    old.close().unwrap();
    let dest = new.path().join("new.bin");
    let mut rows = vec![];
    stage(read(&pack).unwrap(), dest.clone(), &Copying::default())
        .unwrap()
        .commit(42, &mut rows, |items| {
            crate::store::save_to(
                &new.path().join("list.json"),
                43,
                items,
                &crate::list::ListState::default().layout(),
                &Default::default(),
                &[],
                &Default::default(),
            )
        })
        .unwrap();
    let mut list: serde_json::Value =
        serde_json::from_slice(&fs::read(new.path().join("list.json")).unwrap()).unwrap();
    let rows: Vec<Item> = serde_json::from_value(list["items"].take()).unwrap();
    assert!(rows[0].can_start() && rows[0].owns_resume_state());
    assert_eq!(rows[0].downloaded, saved.downloaded());
    let out = Download::resume(
        state_path(&rows[0].dest),
        Default::default(),
        Options::default(),
    )
    .unwrap()
    .wait()
    .await
    .unwrap();
    let mut expected = vec![0; 8 << 20];
    content::fill(7, 0, &mut expected);
    assert_eq!(fs::read(out.path).unwrap(), expected);
    assert!(!server.log().is_empty());
    assert!(
        server
            .log()
            .iter()
            .all(|r| r.range.is_some() && r.if_range.is_some())
    );
    assert!(!state_path(&dest).exists());
}

#[tokio::test]
async fn ftp_change_preserves_import_and_retry_finishes() {
    use sdl_labserver::ftp::{FtpConfig, FtpServer, MODIFIED};
    let server = FtpServer::start(
        "127.0.0.1:0".parse().unwrap(),
        FtpConfig {
            rate: Some(512 << 10),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let url = Url::parse(&server.url("/gen/8M/s17/data.bin")).unwrap();
    let path = pause(&url, dir.path()).await;
    let src = Source {
        torrent: None,
        session: Session::default(),
        url,
        dest: path,
        description: String::new(),
        referer: None,
    };
    let pack = dir.path().join("ftp.sdlpart");
    export(&src, false, &pack, &Copying::default()).unwrap();
    let dest = dir.path().join("copy.bin");
    stage(read(&pack).unwrap(), dest.clone(), &Copying::default())
        .unwrap()
        .commit(1, &mut vec![], |_| Ok(()))
        .unwrap();
    let before = fs::read(part_path(&dest)).unwrap();
    server.set_modified("20261001090000");
    let resume =
        || Download::resume(state_path(&dest), Default::default(), Options::default()).unwrap();
    assert!(matches!(
        resume().wait().await,
        Err(sdl_engine::Error::FileChanged)
    ));
    assert!(fs::read(part_path(&dest)).unwrap() == before);
    assert!(pack.exists() && !dest.exists());
    server.set_modified(MODIFIED);
    let out = resume().wait().await.unwrap();
    let mut expected = vec![0; 8 << 20];
    content::fill(17, 0, &mut expected);
    assert!(fs::read(out.path).unwrap() == expected);
}

#[test]
fn wrong_owner_legacy_validator_and_active_source() {
    let dir = tempfile::tempdir().unwrap();
    let mut src = fixture(dir.path(), 32);
    let pack = dir.path().join("test.sdlpart");
    let lock = naming::reserve(&src.dest).unwrap();
    let save = |s: &Source| export(s, false, &pack, &Copying::default());
    assert!(save(&src).is_err());
    drop(lock);
    let original = src.url.clone();
    src.url.set_path("different");
    assert!(save(&src).is_err());
    assert!(!pack.exists());
    src.url = original;
    let state = state_path(&src.dest);
    let mut json: serde_json::Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    json["validator"] = serde_json::json!("\"original\"");
    fs::write(&state, serde_json::to_vec(&json).unwrap()).unwrap();
    save(&src).unwrap();
    assert_eq!(
        read(&pack)
            .unwrap()
            .manifest
            .resume
            .validators
            .etag
            .as_deref(),
        Some("\"original\"")
    );
}

#[test]
fn cancelling_after_copy_starts_discards_staging_and_keeps_source() {
    let dir = tempfile::tempdir().unwrap();
    let src = fixture(dir.path(), 128 << 20);
    let state = state_path(&src.dest);
    let mut s = ResumeState::load(&state).unwrap();
    s.segments[0].cursor = s.size - 10;
    s.write(&state).unwrap();
    let pack = dir.path().join("interrupted.sdlpart");
    let copy = Copying::default();
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| export(&src, false, &pack, &copy));
        while copy.done.load(Ordering::Relaxed) == 0 && !worker.is_finished() {
            std::thread::sleep(Duration::from_millis(1));
        }
        copy.stop.store(true, Ordering::Relaxed);
        assert_eq!(
            worker.join().unwrap().unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
    });
    assert!(copy.done.load(Ordering::Relaxed) > 0);
    assert!(!pack.exists());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    assert_eq!(ResumeState::load(&state).unwrap(), s);
    assert_eq!(fs::metadata(part_path(&src.dest)).unwrap().len(), s.size);
}

#[test]
fn desktop_dialogs_paint_and_close_without_starting_a_transfer() {
    use std::{cell::Cell, rc::Rc};
    let dir = tempfile::tempdir().unwrap();
    for source in [Some(fixture(dir.path(), 32)), None] {
        let mut dialog = Dialog::new(source);
        let closing = Rc::new(Cell::new(false));
        let close = closing.clone();
        egui::Context::set_immediate_viewport_renderer(move |ctx, viewport| {
            let mut info = egui::ViewportInfo::default();
            if close.get() {
                info.events.push(egui::ViewportEvent::Close);
            }
            let input = egui::RawInput {
                viewport_id: viewport.ids.this,
                viewports: std::iter::once((viewport.ids.this, info)).collect(),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(460., 190.),
                )),
                ..Default::default()
            };
            let mut paint = viewport.viewport_ui_cb;
            let mut out = ctx.run_ui(input, |ui| paint(ui));
            out.textures_delta.clear();
            assert!(!out.shapes.is_empty());
        });
        let ctx = egui::Context::default();
        ctx.set_embed_viewports(false);
        for close in [false, false, true] {
            closing.set(close);
            let mut cancelled = false;
            let mut out = ctx.run_ui(Default::default(), |ui| {
                cancelled = matches!(dialog.show(ui.ctx()), Some(Event::Cancelled));
            });
            out.textures_delta.clear();
            assert_eq!(cancelled, close);
            assert!(dialog.rx.is_none());
        }
    }
}

#[test]
fn encrypted_session_requires_consent_and_never_enters_history() {
    let dir = tempfile::tempdir().unwrap();
    let mut src = fixture(dir.path(), 128);
    src.session = Session {
        private: true,
        cookies: Some("cookie=private-token".into()),
        headers: vec![("authorization".into(), "Bearer only-in-memory".into())],
    };
    let pack = dir.path().join("private.sdlpart");
    let settings = Settings {
        credentials: true,
        password: "a long unique test passphrase".into(),
        ..Default::default()
    };
    let copy = Copying::default();
    assert!(export(&src, false, &pack, &copy).is_err());
    assert!(
        save_package(
            &src,
            &Settings {
                mdm: true,
                ..settings.clone()
            },
            &pack,
            &copy
        )
        .is_err()
    );
    assert!(!pack.exists());
    save_package(&src, &settings, &pack, &copy).unwrap();
    let bytes = fs::read(&pack).unwrap();
    for secret in [
        "secret",
        "private-token",
        "only-in-memory",
        "source.bin",
        "example.org",
    ] {
        assert!(!String::from_utf8_lossy(&bytes).contains(secret));
    }
    assert!(read(&pack).is_err());
    assert!(open_package(&pack, "incorrect", true).is_err());
    let no_auth = open_package(&pack, &settings.password, false).unwrap();
    let item = no_auth.manifest.item(1, dir.path().join("example"));
    assert!(
        item.context.private
            && item.context.cookies.is_none()
            && item.context.curl_headers.is_none()
    );
    let dest = dir.path().join("restored.bin");
    let history = dir.path().join("history.json");
    let mut items = Vec::new();
    let incoming = open_package(&pack, &settings.password, true).unwrap();
    stage(incoming, dest.clone(), &copy)
        .unwrap()
        .commit(2, &mut items, |rows| {
            crate::store::save_to(
                &history,
                3,
                rows,
                &crate::list::ListState::default().layout(),
                &Default::default(),
                &[],
                &Default::default(),
            )
        })
        .unwrap();
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(history).unwrap()).unwrap();
    assert_eq!(saved["items"], serde_json::json!([]));
    let mut headers = reqwest::header::HeaderMap::new();
    crate::curl::apply_headers(&items[0].context, &mut headers);
    assert_eq!(headers["authorization"], "Bearer only-in-memory");
    assert_eq!(items[0].context.cookies, src.session.cookies);
    let state = fs::read_to_string(state_path(&dest)).unwrap();
    assert!(!state.contains("private-token") && !state.contains("only-in-memory"));
    let mut damaged = bytes;
    let offset = damaged.windows(4).position(|s| s == b"PK\x01\x02").unwrap() - 1;
    damaged[offset] ^= 1;
    fs::write(&pack, damaged).unwrap();
    let dest = dir.path().join("broken.bin");
    assert!(
        open_package(&pack, &settings.password, true)
            .and_then(|inc| stage(inc, dest.clone(), &copy))
            .is_err()
    );
    assert!(!has_files(&dest));
}

#[test]
fn mdm_export_matches_stored_format_and_rejects_damaged_data() {
    let dir = tempfile::tempdir().unwrap();
    let src = fixture(dir.path(), 32);
    let path = dir.path().join("test.mdmpart");
    let c = Copying::default();
    save_package(
        &src,
        &Settings {
            mdm: true,
            include: true,
            ..Default::default()
        },
        &path,
        &c,
    )
    .unwrap();
    {
        let mut zip = zip::ZipArchive::new(File::open(&path).unwrap()).unwrap();
        assert_eq!(zip.len(), 2);
        let json: serde_json::Value =
            serde_json::from_reader(zip.by_name("mdm-unfinished.json").unwrap()).unwrap();
        assert_eq!(json["mdm_unfinished"], 1);
        assert!(json.get("private").is_none());
        assert_eq!(json["file_name"], "source.bin");
        assert_eq!(json["resume"]["dest"], "source.bin");
        let mut data = Vec::new();
        zip.by_name("data.bin")
            .unwrap()
            .read_to_end(&mut data)
            .unwrap();
        assert_eq!(data, b"abcxyz");
    }
    let dest = dir.path().join("imported.bin");
    stage(read(&path).unwrap(), dest.clone(), &c)
        .unwrap()
        .commit(1, &mut vec![], |_| Ok(()))
        .unwrap();
    assert_eq!(&fs::read(part_path(&dest)).unwrap()[24..27], b"xyz");
    let mut bytes = fs::read(&path).unwrap();
    let pos = bytes.windows(6).position(|w| w == b"abcxyz").unwrap();
    bytes[pos] ^= 1;
    fs::write(&path, bytes).unwrap();
    let dest = dir.path().join("damaged.bin");
    assert!(stage(read(&path).unwrap(), dest.clone(), &c).is_err());
    assert!(!has_files(&dest));
}

#[test]
fn mdm_import_ignores_plaintext_logins_and_rejects_unsupported_states() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("report.bin.mdmpart");
    let mut json = serde_json::json!({
        "mdm_unfinished":1,"mdm_version":"0.6.0","file_name":"report.bin",
        "private":{"cookies":"sid=ignored","headers":[["Authorization","secret"]]},
        "resume":{"version":1,"url":"https://login:secret@example.org/report","final_url":"https://example.org/report",
            "asked_as_mdm":true,"dest":"report.bin","size":300000,
            "segments":[{"start":0,"cursor":100000,"end":150000},{"start":150000,"cursor":284000,"end":300000}]}
    });
    let write = |value: &serde_json::Value| {
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zip.start_file("mdm-unfinished.json", options).unwrap();
        serde_json::to_writer(&mut zip, value).unwrap();
        zip.start_file("data.bin", options).unwrap();
        let bytes: Vec<_> = (0..100000)
            .chain(150000..284000)
            .map(|i| (i * 31 % 251) as u8)
            .collect();
        zip.write_all(&bytes).unwrap();
        zip.finish().unwrap();
    };
    write(&json);
    {
        let inc = open_package(&path, "", true).unwrap();
        assert!(inc.manifest.session.is_none());
        assert_eq!(
            inc.manifest.resume.url.as_str(),
            "https://example.org/report"
        );
        assert!(inc.manifest.resume.asked_as_sdl);
        assert_eq!(inc.manifest.resume.downloaded(), 234000);
    }
    json["resume"]["content_encoding"] = "gzip".into();
    write(&json);
    assert!(read(&path).is_err());
    json["resume"]["content_encoding"] = serde_json::Value::Null;
    json["mdm_unfinished"] = 2.into();
    write(&json);
    assert!(read(&path).is_err());
}

#[cfg(all(windows, feature = "test-pickers"))]
mod pickers;

#[tokio::test]
async fn transferred_sign_in_resumes_on_cookie_required_server() {
    let server = LabServer::start(Config {
        faults: Faults {
            rate: Some(1 << 20),
            stall_at: Some(4 << 20),
            ..Default::default()
        },
        ..Default::default()
    })
    .await
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let url: Url = server.url("/gen/8M/file.bin?seed=14").parse().unwrap();
    let path = pause(&url, dir.path()).await;
    server.set_faults(Faults {
        require_cookie: Some("sid=transfer".into()),
        ..Default::default()
    });
    tokio::time::timeout(Duration::from_secs(20), server.settled())
        .await
        .unwrap();
    server.clear_log();
    let mut row = Item::new(1, url, path, Category::of("file.bin"));
    row.status = Status::Stopped;
    row.downloaded = ResumeState::load(&state_path(&row.dest))
        .unwrap()
        .downloaded();
    row.context.curl_headers = Some(vec![
        ("cookie".into(), "sid=transfer".into()),
        ("authorization".into(), "Bearer good-transfer".into()),
    ]);
    let pack = dir.path().join("authenticated.sdlpart");
    let settings = Settings {
        credentials: true,
        password: "only for this transfer test".into(),
        ..Default::default()
    };
    save_package(&Source::of(&row), &settings, &pack, &Copying::default()).unwrap();
    let mut rows = Vec::new();
    let dest = dir.path().join("copy.bin");
    stage(
        open_package(&pack, &settings.password, true).unwrap(),
        dest.clone(),
        &Copying::default(),
    )
    .unwrap()
    .commit(2, &mut rows, |_| Ok(()))
    .unwrap();
    let mut headers = reqwest::header::HeaderMap::new();
    crate::curl::apply_headers(&rows[0].context, &mut headers);
    let out = Download::resume(state_path(&dest), headers, Options::default())
        .unwrap()
        .wait()
        .await
        .unwrap();
    let mut expected = vec![0; 8 << 20];
    content::fill(14, 0, &mut expected);
    assert!(fs::read(out.path).unwrap() == expected);
    let log = server.log();
    assert!(
        !log.is_empty()
            && log
                .iter()
                .all(|r| r.cookie.as_deref() == Some("sid=transfer")
                    && r.authorization
                        .as_deref()
                        .is_some_and(|v| v.starts_with("Bearer good")))
    );
}
