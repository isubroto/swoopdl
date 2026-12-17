use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sdl_engine::download::State;
use sdl_engine::{Destination, Download, Options, Request};
use sdl_extract::check::{Damage, Test, Verdict, test};
use sdl_labserver::{Config, Faults, LabServer};
use zip::write::SimpleFileOptions;

const HOW: Test<'static> = Test {
    tool: None,
    cancel: None,
    progress: None,
};

fn fixture(path: &Path, fill: u8) -> Vec<u8> {
    let mut archive = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for name in ["one.txt", "two.txt", "three.txt"] {
        archive
            .start_file(
                name,
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
            )
            .unwrap();
        archive.write_all(&vec![fill; 96 * 1024]).unwrap();
    }
    archive.finish().unwrap();
    std::fs::read(path).unwrap()
}

fn damage(path: &Path, original: &[u8]) -> (Vec<u8>, Damage) {
    let mut zip = zip::ZipArchive::new(io::Cursor::new(original)).unwrap();
    let mut damaged = original.to_vec();
    for index in [0, 2] {
        let entry = zip.by_index(index).unwrap();
        damaged[entry.data_start().unwrap() as usize + 100] ^= 0x01;
    }
    std::fs::write(path, &damaged).unwrap();
    let Verdict::Damaged(report) = test(path, &HOW).unwrap() else {
        panic!("missed corruption")
    };
    assert_eq!(report.entries, ["one.txt", "three.txt"]);
    assert_eq!(report.ranges.as_ref().unwrap().len(), 2);
    (damaged, report)
}

#[test]
fn rejects_overlapping_zip_entries_and_inconsistent_expanded_size() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("metadata.zip");
    let original = fixture(&path, b'a');
    let zip = zip::ZipArchive::new(io::Cursor::new(&original)).unwrap();
    let central = usize::try_from(zip.central_directory_start()).unwrap();
    assert_eq!(&original[central..central + 4], b"PK\x01\x02");

    // The first member's declared compressed data extends into the second member.
    let mut overlap = original.clone();
    overlap[central + 20..central + 24].copy_from_slice(&(128u32 * 1024).to_le_bytes());
    std::fs::write(&path, overlap).unwrap();
    let Verdict::Damaged(report) = test(&path, &HOW).unwrap() else {
        panic!("accepted overlapping ZIP members")
    };
    assert_eq!(report.said, "ZIP entries overlap");
    assert!(report.ranges.is_none());

    // Unchanged data and CRC, but the expanded length claimed by the directory is wrong.
    let mut mismatch = original;
    mismatch[central + 24..central + 28].copy_from_slice(&(96u32 * 1024 - 1).to_le_bytes());
    std::fs::write(&path, mismatch).unwrap();
    let Verdict::Damaged(report) = test(&path, &HOW).unwrap() else {
        panic!("accepted an incorrect expanded length")
    };
    assert_eq!(report.entries, ["one.txt"]);
}

#[test]
fn locates_a_damaged_first_local_header() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("local-header.zip");
    let mut bytes = fixture(&path, b'a');
    let zip = zip::ZipArchive::new(io::Cursor::new(&bytes)).unwrap();
    let next = zip.by_index_data(1).unwrap().header_start();
    bytes[0] ^= 1;
    std::fs::write(&path, bytes).unwrap();

    let Verdict::Damaged(report) = test(&path, &HOW).unwrap() else {
        panic!("missed first local header corruption")
    };
    assert_eq!(report.entries, ["one.txt"]);
    assert_eq!(report.ranges, Some(vec![(0, next)]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn checks_and_repairs_a_real_http_zip_without_replacing_it_on_failure() {
    let assets = tempfile::tempdir().unwrap();
    let downloads = tempfile::tempdir().unwrap();
    let upstream = assets.path().join("actual.zip");
    let local = downloads.path().join("actual.zip");
    let original = fixture(&upstream, b'a');
    let lab = LabServer::start(Config {
        files: Some(assets.path().into()),
        ..Config::default()
    })
    .await
    .unwrap();
    let request = Request {
        url: lab.url("/files/actual.zip").parse().unwrap(),
        headers: Default::default(),
        dest: Destination::File(local.clone()),
    };
    let options = Options {
        proxy: sdl_engine::Proxy::None,
        ..Options::default()
    };
    let download = Download::start(request, options.clone());
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        while !matches!(
            download.snapshot().state,
            State::Done | State::Failed | State::Cancelled
        ) {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let source = download
        .repair_source()
        .expect("preserved original ZIP validators");
    download.wait().await.unwrap();
    assert_eq!(test(&local, &HOW).unwrap(), Verdict::Whole);
    lab.settled().await;

    let (damaged, report) = damage(&local, &original);
    let repair = |before_commit: fn(&Path) -> io::Result<()>, cancel: Arc<AtomicBool>| {
        let modified = local.metadata().unwrap().modified().unwrap();
        let (local, report, source, options) = (
            local.clone(),
            report.clone(),
            source.clone(),
            options.clone(),
        );
        tokio::task::spawn_blocking(move || {
            sdl_extract::repair::zip(
                &local,
                modified,
                &report,
                &source,
                (Default::default(), options),
                &Test {
                    cancel: Some(&cancel),
                    ..HOW
                },
                |_| before_commit(&local),
            )
        })
    };
    let active = || Arc::new(AtomicBool::new(false));
    let allow_commit = |_: &Path| Ok(());

    // A different archive of the same size must fail If-Range and leave the damaged original.
    assert_eq!(fixture(&upstream, b'b').len(), original.len());
    lab.clear_log();
    assert!(repair(allow_commit, active()).await.unwrap().is_err());
    assert_eq!(std::fs::read(&local).unwrap(), damaged);
    assert_eq!(lab.log()[0].status, 200);

    std::fs::write(&upstream, &original).unwrap();
    let reject_commit = |_: &Path| Err(io::Error::other("Scanner rejected the staged file"));
    assert!(repair(reject_commit, active()).await.unwrap().is_err());
    assert_eq!(std::fs::read(&local).unwrap(), damaged);

    // A write to the original during staging must survive an otherwise successful repair.
    let edit_original = |path: &Path| {
        let mut file = std::fs::OpenOptions::new().write(true).open(path)?;
        file.write_all(b"edit")?;
        file.set_times(std::fs::FileTimes::new().set_modified(std::time::SystemTime::UNIX_EPOCH))
    };
    assert!(repair(edit_original, active()).await.unwrap().is_err());
    assert_eq!(&std::fs::read(&local).unwrap()[..4], b"edit");
    std::fs::write(&local, &damaged).unwrap();

    // Interrupt a repair while its first range response is delayed.
    lab.set_faults(Faults {
        range_latency_ms: Some(5_000),
        ..Faults::default()
    });
    let cancel = active();
    let interrupted = repair(allow_commit, cancel.clone());
    tokio::time::timeout(Duration::from_secs(3), async {
        while downloads.path().read_dir().unwrap().count() == 1 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    cancel.store(true, Ordering::Relaxed);
    let error = tokio::time::timeout(Duration::from_secs(2), interrupted)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    assert_eq!(std::fs::read(&local).unwrap(), damaged);
    assert_eq!(downloads.path().read_dir().unwrap().count(), 1);
    // One transient HTTP failure should retry only the failed range.
    let last = lab.log().iter().map(|request| request.req).max().unwrap();
    lab.set_faults(Faults {
        fail_first: Some(last + 1),
        ..Faults::default()
    });
    lab.clear_log();
    let ranges = report.ranges.as_ref().unwrap();
    let expected: u64 = ranges.iter().map(|(start, end)| end - start).sum();
    assert_eq!(
        repair(allow_commit, active()).await.unwrap().unwrap(),
        expected
    );
    assert!(expected < original.len() as u64);
    assert_eq!(test(&local, &HOW).unwrap(), Verdict::Whole);
    assert_eq!(std::fs::read(&local).unwrap(), original);
    let requests = lab.log();
    assert_eq!(requests.len(), ranges.len() + 1);
    assert_eq!(requests[0].status, 503);
    assert_eq!(requests[0].range, requests[1].range);
    for (request, (start, end)) in requests[1..].iter().zip(ranges) {
        assert_eq!(request.method, "GET");
        assert_eq!(
            request.range.as_deref(),
            Some(format!("bytes={start}-{}", end - 1).as_str())
        );
        assert!(request.if_range.is_some());
        assert_eq!(request.status, 206);
    }
    assert_eq!(
        downloads.path().read_dir().unwrap().count(),
        1,
        "repair staging cleaned up"
    );
}

#[test]
fn verifies_real_rar_and_detects_payload_corruption() {
    // RAR5, made with `rar a -m0 -ep -ts- sample.rar payload.txt`.
    let bytes = b"Rar!\x1a\x07\x01\x003\x92\xb5\xe5\x0a\x01\x05\x06\x00\x05\x01\x01\x80\x80\x00\xd6\x9fB\x90\x1b\x02\x02\xa5\x00\x04\xa5\x00 61*(\x80\x00\x00\x0bpayload.txtSwoopdl archive verification fixture.\x1dwVQ\x03\x05\x04\x00";
    let dir = tempfile::tempdir().unwrap();
    let rar = dir.path().join("actual.rar");
    std::fs::write(&rar, bytes).unwrap();
    assert!(matches!(test(&rar, &HOW), Err(sdl_extract::Error::NoTool)));
    let Some(tool) = sdl_extract::find_7zip() else {
        return;
    };
    let how = Test {
        tool: Some(&tool),
        ..HOW
    };
    assert_eq!(test(&rar, &how).unwrap(), Verdict::Whole);
    let mut damaged = bytes.to_vec();
    damaged[55] ^= 0x01;
    std::fs::write(&rar, damaged).unwrap();
    let Verdict::Damaged(report) = test(&rar, &how).unwrap() else {
        panic!("missed RAR corruption")
    };
    assert_eq!(report.entries, ["payload.txt"]);
    assert!(report.ranges.is_none());
}
