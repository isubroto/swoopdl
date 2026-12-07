use std::fs;
use std::io::Read;

use sdl_tools::local_media::pack;

#[test]
fn packs_files_with_matching_names_without_losing_data() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("clip.txt");
    let nested = dir.path().join("nested");
    fs::create_dir(&nested).unwrap();
    let second = nested.join("clip.txt");
    fs::write(&first, b"first").unwrap();
    fs::write(&second, b"second").unwrap();
    let output = dir.path().join("clips.zip");

    pack(&[first, second], &output, || false).unwrap();

    let mut zip = zip::ZipArchive::new(fs::File::open(output).unwrap()).unwrap();
    assert_eq!(zip.len(), 2);
    for (name, expected) in [("clip.txt", "first"), ("clip (2).txt", "second")] {
        let mut contents = String::new();
        zip.by_name(name)
            .unwrap()
            .read_to_string(&mut contents)
            .unwrap();
        assert_eq!(contents, expected);
    }
}

#[test]
fn keeps_existing_output_and_discards_failed_archive() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.txt");
    let existing = dir.path().join("existing.zip");
    let absent = dir.path().join("absent.zip");
    fs::write(&source, b"source").unwrap();
    fs::write(&existing, b"keep me").unwrap();

    assert!(pack(std::slice::from_ref(&source), &existing, || false).is_err());
    assert!(pack(&[source, dir.path().join("missing.txt")], &absent, || false).is_err());
    assert_eq!(fs::read(existing).unwrap(), b"keep me");
    assert!(!absent.exists());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn cancelled_pack_discards_partial_output() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.bin");
    fs::write(&source, vec![b'x'; 2 * 1024 * 1024]).unwrap();
    let output = dir.path().join("archive.zip");
    let checks = std::cell::Cell::new(0);
    let error = pack(&[source], &output, || {
        checks.set(checks.get() + 1);
        checks.get() >= 3
    })
    .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::Interrupted);
    assert!(!output.exists());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
#[ignore = "requires SDL_TEST_FFMPEG pointing to an FFmpeg executable"]
fn creates_thumbnails_and_converts_with_ffmpeg() {
    use std::path::PathBuf;
    use std::process::Command;

    use sdl_tools::Installed;
    use sdl_tools::local_media::{Profile, convert, thumbnail};

    let tool = Installed {
        version: "test".into(),
        exe: PathBuf::from(std::env::var_os("SDL_TEST_FFMPEG").unwrap()),
    };
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("original — clip.mkv");
    assert!(
        Command::new(&tool.exe)
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=160x90:rate=12:duration=1"
            ])
            .args([
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1",
                "-c:v",
                "mpeg4",
                "-c:a",
                "pcm_s16le"
            ])
            .arg(&source)
            .status()
            .unwrap()
            .success()
    );

    let png = thumbnail(&tool, &source).unwrap();
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    let image = dir.path().join("frame.png");
    fs::write(&image, png).unwrap();
    for (index, (input, profile)) in [
        (&source, Profile::Mp4),
        (&source, Profile::CompressedMp4),
        (&source, Profile::Mp3),
        (&image, Profile::Jpeg),
        (&image, Profile::CompressedJpeg),
    ]
    .into_iter()
    .enumerate()
    {
        let output = dir
            .path()
            .join(format!("result-{index}.{}", profile.extension()));
        convert(&tool, input, profile, &output, || false).unwrap();
        assert!(
            Command::new(&tool.exe)
                .args(["-v", "error", "-i"])
                .arg(&output)
                .args(["-f", "null", "-"])
                .status()
                .unwrap()
                .success()
        );
    }
    assert!(thumbnail(&tool, &dir.path().join("result-3.jpg")).is_ok());
    let output = dir.path().join("cancelled.mp4");
    assert_eq!(
        convert(&tool, &source, Profile::Mp4, &output, || true)
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::Interrupted
    );
    assert!(!output.exists());
}
