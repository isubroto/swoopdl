//! End-to-end: the engine downloads from a labserver (with faults) and the file is verified
//! byte for byte against the generator.

use sdl_engine::{Destination, Download, Options, Request};
use sdl_labserver::{Config, Faults, LabServer, LogEntry, content};

/// How long a test waits for the lab server's log to take in every request (`settled`).
const SETTLE: std::time::Duration = std::time::Duration::from_secs(20);

async fn server(faults: &str) -> LabServer {
    LabServer::start(Config {
        faults: Faults::parse(faults).unwrap(),
        ..Config::default()
    })
    .await
    .unwrap()
}

fn fast_opts() -> Options {
    Options {
        retry_delay: std::time::Duration::from_millis(50),
        ..Options::default()
    }
}

#[tokio::test]
async fn raw_deflate_download_saves_decoded_xml() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    // Raw DEFLATE, as served by Bilibili's comment endpoint.
    let payload = [
        179, 201, 180, 179, 73, 177, 75, 206, 207, 205, 77, 205, 43, 177, 209, 79, 177, 179, 209,
        207, 180, 3, 0,
    ];
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/123.xml", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            request.push(socket.read_u8().await.unwrap());
        }
        assert!(
            !String::from_utf8_lossy(&request)
                .to_ascii_lowercase()
                .contains("\r\nrange:")
        );
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Encoding: deflate\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload.len(),
        );
        socket.write_all(response.as_bytes()).await.unwrap();
        socket.write_all(&payload).await.unwrap();
    });
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("video.danmaku.xml");
    let request = Request {
        url: url.parse().unwrap(),
        dest: Destination::File(dest.clone()),
        headers: Default::default(),
    };
    let opts = Options {
        decode_raw_deflate: true,
        ..fast_opts()
    };
    tokio::time::timeout(SETTLE, Download::start(request, opts).wait())
        .await
        .unwrap()
        .unwrap();
    server.await.unwrap();
    assert_eq!(std::fs::read(dest).unwrap(), b"<i><d>comment</d></i>");
}

#[tokio::test]
async fn mirror_failover_only_publishes_the_expected_bytes() {
    use sha2::{Digest, Sha256};

    let s = server("").await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("file.bin");
    let mut expected = vec![0; 1 << 16];
    content::fill(7, 0, &mut expected);
    let mut opts = fast_opts();
    opts.checksum = Some(sdl_engine::verify::Hash {
        algo: sdl_engine::verify::Algo::Sha256,
        value: Sha256::digest(&expected).to_vec(),
    });
    opts.mirrors = vec![
        s.url("/gen/64K/wrong.bin?seed=8").parse().unwrap(),
        s.url("/gen/64K/right.bin?seed=7").parse().unwrap(),
    ];
    let req = Request {
        url: s.url("/gen/invalid/primary.bin").parse().unwrap(),
        headers: [
            (reqwest::header::COOKIE, "session=test".parse().unwrap()),
            (
                reqwest::header::AUTHORIZATION,
                "Bearer test".parse().unwrap(),
            ),
            (
                reqwest::header::REFERER,
                "https://primary.test/private".parse().unwrap(),
            ),
        ]
        .into_iter()
        .collect(),
        dest: Destination::File(dest.clone()),
    };
    let mut without_hash = opts.clone();
    without_hash.checksum = None;
    assert!(matches!(
        Download::start(req.clone(), without_hash).wait().await,
        Err(sdl_engine::Error::Status(s)) if s.as_u16() == 404
    ));
    tokio::time::timeout(SETTLE, s.settled()).await.unwrap();
    assert!(
        s.log()
            .iter()
            .all(|entry| entry.path == "/gen/invalid/primary.bin")
    );

    let mut wrong_only = opts.clone();
    wrong_only.mirrors.truncate(1);
    let error = Download::start(req.clone(), wrong_only)
        .wait()
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        sdl_engine::download::Error::ChecksumMismatch(_)
    ));
    assert!(!dest.exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);

    let outcome = Download::start(req, opts).wait().await.unwrap();
    assert_eq!(outcome.path, dest);
    assert_eq!(std::fs::read(dest).unwrap(), expected);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    tokio::time::timeout(SETTLE, s.settled()).await.unwrap();
    let log = s.log();
    assert!(
        log.iter()
            .any(|entry| entry.path == "/gen/invalid/primary.bin"
                && entry.cookie.is_some()
                && entry.authorization.is_some()
                && entry.referer.is_some())
    );
    let mirrors: Vec<_> = log
        .iter()
        .filter(|entry| entry.path != "/gen/invalid/primary.bin")
        .collect();
    assert!(!mirrors.is_empty());
    assert!(mirrors.iter().all(|entry| entry.cookie.is_none()
        && entry.authorization.is_none()
        && entry.referer.is_none()));
}

#[tokio::test]
async fn mirror_failover_keeps_primary_resume_state_until_a_mirror_verifies() {
    use sdl_engine::{planner::SavedSegment, state::ResumeState};
    use sha2::{Digest, Sha256};

    let s = server("").await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("file.bin");
    let part = sdl_engine::naming::part_path(&dest);
    let state = sdl_engine::state::state_path(&dest);
    let primary: url::Url = s.url("/gen/invalid/primary.bin").parse().unwrap();
    let mut expected = vec![0; 1 << 16];
    content::fill(7, 0, &mut expected);
    let mut partial = vec![0; expected.len()];
    partial[..1024].copy_from_slice(&expected[..1024]);
    std::fs::write(&part, &partial).unwrap();
    let mut saved = ResumeState::new(
        primary.clone(),
        primary,
        dest.clone(),
        expected.len() as u64,
        Default::default(),
    );
    saved.segments.push(SavedSegment {
        start: 0,
        cursor: 1024,
        end: expected.len() as u64,
    });
    saved.write(&state).unwrap();
    let mut opts = fast_opts();
    opts.max_connections = 1;
    opts.checksum = Some(sdl_engine::verify::Hash {
        algo: sdl_engine::verify::Algo::Sha256,
        value: Sha256::digest(&expected).to_vec(),
    });
    opts.mirrors = vec![s.url("/gen/64K/wrong.bin?seed=8").parse().unwrap()];
    let dl = Download::resume(state.clone(), Default::default(), opts.clone()).unwrap();
    assert!(matches!(
        dl.wait().await,
        Err(sdl_engine::Error::ChecksumMismatch(_))
    ));
    assert_eq!(std::fs::read(&part).unwrap(), partial);
    assert_eq!(ResumeState::load(&state).unwrap().downloaded(), 1024);
    assert!(!dest.exists());

    opts.mirrors = vec![s.url("/gen/64K/right.bin?seed=7").parse().unwrap()];
    let dl = Download::resume(state.clone(), Default::default(), opts).unwrap();
    assert_eq!(dl.wait().await.unwrap().path, dest);
    assert_eq!(std::fs::read(dest).unwrap(), expected);
    assert!(!part.exists());
    assert!(!state.exists());
}

/// Download `path` from `s` into a temp dir; returns the log and the verified size.
async fn fetch(s: &LabServer, path: &str, seed: u64, opts: Options) -> (Vec<LogEntry>, u64) {
    let dir = tempfile::tempdir().unwrap();
    let req = Request {
        url: s.url(path).parse().unwrap(),
        headers: Default::default(),
        dest: Destination::Dir(dir.path().to_owned()),
    };
    let out = Download::start(req, opts)
        .wait()
        .await
        .expect("download succeeds");
    let data = std::fs::read(&out.path).unwrap();
    let mut want = vec![0; data.len()];
    content::fill(seed, 0, &mut want);
    assert!(data == want, "content mismatch");
    assert_eq!(data.len() as u64, out.size);
    // The server logs a request when its response body is dropped, which can trail the client:
    // wait until every one is in the log (and its connection slot is free).
    tokio::time::timeout(SETTLE, s.settled())
        .await
        .expect("every request ends");
    (s.log(), out.size)
}

#[tokio::test]
async fn speed_balancing_preserves_file_with_unequal_connections() {
    for balance_by_speed in [true, false] {
        let s = server("rate=4M&slow_every=2&slow_rate=1M").await;
        let opts = Options {
            max_connections: 2,
            balance_by_speed,
            ..fast_opts()
        };
        let (log, size) = fetch(&s, "/gen/8M/balance.bin?seed=71", 71, opts).await;
        assert_eq!(size, 8 << 20);
        assert!(log.iter().any(|r| r.rate == Some(1 << 20)));
        assert!(log.iter().filter(|r| r.range.is_some()).count() >= 2);
    }
}

fn max_concurrent(log: &[LogEntry]) -> usize {
    let mut edges: Vec<(u64, i32)> = log
        .iter()
        .flat_map(|e| [(e.t_start_ms, 1), (e.t_end_ms, -1)])
        .collect();
    edges.sort();
    edges
        .iter()
        .scan(0, |n, (_, d)| {
            *n += d;
            Some(*n)
        })
        .max()
        .unwrap_or(0) as usize
}

#[tokio::test]
async fn segmented_download_uses_many_connections() {
    let s = server("rate=4M").await;
    let (log, size) = fetch(&s, "/gen/8M/a.bin?seed=1", 1, fast_opts()).await;
    assert_eq!(size, 8 << 20);
    // The probe plus one ranged request per other connection (more only if a split happens,
    // which depends on timing when all connections run at the same speed).
    let ranged = log.iter().filter(|e| e.status == 206).count();
    let others = Options::default().max_connections as usize - 1;
    assert!(
        ranged >= others,
        "expected ≥ {others} ranged requests, got {ranged}"
    );
    assert!(max_concurrent(&log) >= 4, "connections ran in parallel");
}

#[tokio::test]
async fn connections_skip_a_dead_address() {
    let s = server("").await;
    let port = s.url("/").parse::<url::Url>().unwrap().port().unwrap();
    // The host's first address never answers (TEST-NET-1); the second is the lab server.
    // A connect timeout long enough that waiting on the dead address can't pass for a slow
    // machine (#136): 60 s per address, against the 30 s the whole download is given.
    let opts = Options {
        hosts: vec![(
            "mirror.test".into(),
            vec!["192.0.2.1".parse().unwrap(), "127.0.0.1".parse().unwrap()],
        )],
        connect_timeout: std::time::Duration::from_secs(120),
        ..Options::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let req = Request {
        url: format!("http://mirror.test:{port}/gen/2M?seed=19")
            .parse()
            .unwrap(),
        headers: Default::default(),
        dest: Destination::Dir(dir.path().to_owned()),
    };
    // Without the race every connection would wait 60 s on the dead address (half the connect
    // timeout) before trying the next. A 3 s budget failed on a starved CPU, where 2 MiB alone
    // can take longer (#136).
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        Download::start(req, opts).wait(),
    )
    .await
    .expect("the connections waited for the dead address")
    .expect("completes");
    let mut want = vec![0; 2 << 20];
    content::fill(19, 0, &mut want);
    assert!(
        std::fs::read(&out.path).unwrap() == want,
        "content mismatch"
    );
}

#[tokio::test]
async fn a_slow_download_does_not_rewrite_its_state_every_tick() {
    let s = server("rate=4K").await;
    let dir = tempfile::tempdir().unwrap();
    let req = Request {
        url: s.url("/gen/1M/slow.bin?seed=22").parse().unwrap(),
        headers: Default::default(),
        dest: Destination::Dir(dir.path().to_owned()),
    };
    let opts = Options {
        save_interval: std::time::Duration::from_millis(50),
        ..fast_opts()
    };
    let dl = Download::start(req, opts);
    let state = loop {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        if let Some(f) = dl.snapshot().file {
            let p = sdl_engine::state::state_path(&f);
            if p.exists() {
                break p;
            }
        }
    };
    let first = std::fs::read(&state).unwrap();
    // Save ticks while bytes trickle in: no flush is due, nothing is rewritten. Waits for the
    // bytes themselves, not a time (#201: on a starved CPU none had come in a second): the first
    // ones, then more, over at least a second (20 ticks; fewer on a starved CPU, never none).
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let running = &dl;
    let bytes_in = move |more_than: u64| async move {
        while running.snapshot().downloaded <= more_than {
            assert!(std::time::Instant::now() < deadline, "no bytes came in");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        running.snapshot().downloaded
    };
    let ticks = tokio::time::sleep(std::time::Duration::from_secs(1));
    let early = bytes_in(0).await;
    bytes_in(early).await;
    ticks.await;
    assert_eq!(
        std::fs::read(&state).unwrap(),
        first,
        "rewritten between flushes"
    );
    // Pausing always flushes and records the progress.
    dl.cancel();
    let _ = dl.wait().await;
    let last = sdl_engine::state::ResumeState::load(&state).unwrap();
    assert!(last.downloaded() > 0);
    assert_ne!(std::fs::read(&state).unwrap(), first);
}

#[tokio::test]
async fn a_global_cap_is_shared_by_all_downloads() {
    let s = server("").await;
    // Timed from the cap's start: its budget builds up from then on, however long the
    // downloads take to start (a burst of up to a second's), so 2 MiB can't take less than 2 s.
    let started = std::time::Instant::now();
    let global = std::sync::Arc::new(sdl_engine::limiter::Limiter::new(Some(1 << 20)));
    let opts = Options {
        global: Some(global),
        ..fast_opts()
    };
    let (a, b) = tokio::join!(
        fetch(&s, "/gen/1M/a.bin?seed=25", 25, opts.clone()),
        fetch(&s, "/gen/1M/b.bin?seed=26", 26, opts.clone()),
    );
    assert_eq!((a.1, b.1), (1 << 20, 1 << 20));
    // 2 MiB through one 1 MiB/s cap.
    let took = started.elapsed();
    assert!(
        took >= std::time::Duration::from_millis(1700),
        "took {took:?}"
    );
}

/// The SHA-256 of generated content `seed` of `size` bytes.
fn sha256_of(seed: u64, size: usize) -> sdl_engine::verify::Hash {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("want");
    let mut want = vec![0; size];
    content::fill(seed, 0, &mut want);
    std::fs::write(&p, &want).unwrap();
    let algo = sdl_engine::verify::Algo::Sha256;
    sdl_engine::verify::Hash {
        algo,
        value: sdl_engine::verify::digest(&p, algo).unwrap(),
    }
}

#[tokio::test]
async fn a_known_checksum_is_verified() {
    let s = server("").await;
    let opts = Options {
        checksum: Some(sha256_of(27, 1 << 20)),
        ..fast_opts()
    };
    let (_, size) = fetch(&s, "/gen/1M/ok.bin?seed=27", 27, opts).await;
    assert_eq!(size, 1 << 20);
}

#[tokio::test]
async fn a_wrong_checksum_fails_and_keeps_the_data() {
    let s = server("").await;
    let dir = tempfile::tempdir().unwrap();
    let req = Request {
        url: s.url("/gen/1M/bad.bin?seed=28").parse().unwrap(),
        headers: Default::default(),
        dest: Destination::Dir(dir.path().to_owned()),
    };
    let opts = Options {
        checksum: Some(sha256_of(99, 1 << 20)),
        ..fast_opts()
    };
    let err = Download::start(req, opts).wait().await.unwrap_err();
    assert!(
        matches!(err, sdl_engine::Error::ChecksumMismatch("SHA-256")),
        "{err}"
    );
    assert!(
        dir.path().join("bad.bin.sdl.part").exists(),
        "the data is kept"
    );
    assert!(!dir.path().join("bad.bin").exists());
}

#[tokio::test]
async fn the_event_log_tells_what_happened() {
    // Every response is cut after 300 KiB, so a retry is certain (#123). Cutting only every
    // third request left it to timing: on a busy machine that request could be a part under
    // 300 KiB, be taken over before it got there, or be cut after its part was already done,
    // and the download then had nothing to retry.
    let s = server("rate=8M&drop_after=300K").await;
    let dir = tempfile::tempdir().unwrap();
    let req = Request {
        url: s.url("/gen/4M/log.bin?seed=29").parse().unwrap(),
        headers: Default::default(),
        dest: Destination::Dir(dir.path().to_owned()),
    };
    let dl = Download::start(req, fast_opts());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let snap = loop {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let snap = dl.snapshot();
        if snap.state == sdl_engine::download::State::Done {
            break snap;
        }
        assert!(std::time::Instant::now() < deadline, "never finished");
    };
    let texts: Vec<&str> = snap.events.iter().map(|e| e.text.as_str()).collect();
    assert!(texts[0].starts_with("Connected to 127.0.0.1"), "{texts:?}");
    assert!(texts.iter().any(|t| t.contains("retrying")), "{texts:?}");
    assert!(texts.last().unwrap().starts_with("Complete"), "{texts:?}");
    assert!(snap.events.windows(2).all(|w| w[0].seq < w[1].seq));
}

#[tokio::test]
async fn a_host_connection_limit_is_learned_and_reused() {
    // The cap is learned from the connections seen receiving at once when others are refused.
    // On a starved CPU the first connection (the probe) could finish its part before the second
    // had its first bytes, so only one was ever seen and the cap learned was 1 (#136). Now the
    // byte at 256 KiB, inside the probe's part however the file is split, is held back until
    // the cap is learned: the probe keeps receiving while the other connection fetches the rest.
    let s = server("rate=2M&max_conns=2&stall_at=256K").await;
    let limits = std::sync::Arc::new(sdl_engine::hosts::HostLimits::default());
    let opts = Options {
        host_limits: Some(limits.clone()),
        ..fast_opts()
    };
    let dir = tempfile::tempdir().unwrap();
    let req = Request {
        url: s.url("/gen/4M/a.bin?seed=30").parse().unwrap(),
        headers: Default::default(),
        dest: Destination::Dir(dir.path().to_owned()),
    };
    let dl = Download::start(req, opts.clone());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while limits.cap("127.0.0.1") != Some(2) {
        assert!(
            std::time::Instant::now() < deadline,
            "the cap learned: {:?}",
            limits.learned()
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    s.set_faults(Faults::parse("rate=2M&max_conns=2").unwrap());
    let out = dl.wait().await.expect("download succeeds");
    let mut want = vec![0; 4 << 20];
    content::fill(30, 0, &mut want);
    assert!(
        std::fs::read(&out.path).unwrap() == want,
        "content mismatch"
    );
    // Every request of the first download has ended and given its slot back.
    tokio::time::timeout(SETTLE, s.settled())
        .await
        .expect("every request ends");
    assert!(s.log().iter().any(|e| e.outcome == "fault:max_conns"));
    assert_eq!(limits.cap("127.0.0.1"), Some(2), "{:?}", limits.learned());
    // The next download from the host opens only what it allows: nothing is refused for a
    // connection too many. A connection that reconnects (its part done, it takes over or
    // splits another) can still be refused once: the server sees that the client dropped its
    // previous response only when it next writes to it, and on a starved CPU the new request
    // can come first (#224). That refusal is told by the server's count at the time: one of
    // the responses holding the slots had been sent up to where another part begins, so the
    // client had all it needed of it and had dropped it, or was about to.
    s.clear_log();
    let (second, size) = fetch(&s, "/gen/4M/b.bin?seed=31", 31, opts).await;
    assert_eq!(size, 4 << 20);
    let starts: Vec<u64> = second
        .iter()
        .filter(|e| matches!(e.status, 200 | 206))
        .map(|e| e.body_start)
        .collect();
    let done = |h: &sdl_labserver::Held| starts.iter().any(|&s| h.from < s && s <= h.sent_to);
    let too_many: Vec<_> = second
        .iter()
        .filter(|e| e.outcome == "fault:max_conns" && !e.held.iter().any(done))
        .collect();
    assert!(
        too_many.is_empty(),
        "refused: {:?}; requests: {:?}",
        too_many.iter().map(|e| &e.held).collect::<Vec<_>>(),
        second
            .iter()
            .map(|e| (e.body_start, e.bytes_sent, &e.outcome))
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn a_burst_of_refusals_does_not_lock_the_download_to_one_connection() {
    let s = server("rate=4M&max_conns=1&stall_at=256K&range_latency_ms=100").await;
    let limits = std::sync::Arc::new(sdl_engine::hosts::HostLimits::default());
    let opts = Options {
        host_limits: Some(limits.clone()),
        max_connections: 4,
        retry_delay: std::time::Duration::from_secs(1),
        ..fast_opts()
    };
    let dir = tempfile::tempdir().unwrap();
    let req = Request {
        url: s.url("/gen/4M/recover.bin?seed=34").parse().unwrap(),
        headers: Default::default(),
        dest: Destination::Dir(dir.path().to_owned()),
    };
    let dl = Download::start(req, opts);
    tokio::time::timeout(SETTLE, async {
        while s
            .log()
            .iter()
            .filter(|e| e.outcome == "fault:max_conns")
            .count()
            < 3
        {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        // Free slots after the startup burst, while the first connection still holds its range.
        s.set_faults(Faults::parse("rate=4M&stall_at=256K").unwrap());
        while dl
            .snapshot()
            .connections
            .iter()
            .filter(|c| matches!(c.status, sdl_engine::download::ConnStatus::Receiving))
            .count()
            < 2
        {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("another connection joins when the server has room");
    s.set_faults(Faults::parse("rate=4M").unwrap());
    let out = dl.wait().await.expect("download succeeds");
    let mut want = vec![0; 4 << 20];
    content::fill(34, 0, &mut want);
    assert!(std::fs::read(out.path).unwrap() == want, "content mismatch");
    assert_eq!(limits.cap("127.0.0.1"), None);
}

#[tokio::test]
async fn a_refusal_below_the_learned_cap_is_retried() {
    // The cap (2) is known, but a slot is still held elsewhere (here another client; in practice
    // a connection of ours that just closed and the server hasn't noticed yet): the second
    // connection is refused while only one works. It must come back once the slot frees, not
    // leave the whole file to one connection (benchmark 2026-10-29).
    // The other client's slot is held by the test until our download has been refused (#136:
    // a blocking request could end before our second connection asked). Our download can't
    // finish meanwhile either: the server holds back its byte at 6 MiB until a second connection
    // has joined, so on a starved CPU the first one can't fetch the whole file alone before it.
    let s = server("rate=2M&max_conns=2&stall_at=6M").await;
    let ip: std::net::IpAddr = "127.0.0.1".parse().unwrap();
    let limits = std::sync::Arc::new(sdl_engine::hosts::HostLimits::default());
    limits.refused("127.0.0.1", 2);
    limits.refused("127.0.0.1", 2);
    let blocker = s.hold_slot(ip);
    let opts = Options {
        host_limits: Some(limits),
        // Room to come back after the slot frees, however slowly the test notices the refusal.
        max_retries: 8,
        ..fast_opts()
    };
    let dir = tempfile::tempdir().unwrap();
    let req = Request {
        url: s.url("/gen/8M/c.bin?seed=33").parse().unwrap(),
        headers: Default::default(),
        dest: Destination::Dir(dir.path().to_owned()),
    };
    let dl = Download::start(req, opts);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !s
        .log()
        .iter()
        .any(|e| e.path.contains("c.bin") && e.outcome == "fault:max_conns")
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the blocker held a slot"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    // The slot frees: a second connection can join, and once it has the first may go on.
    drop(blocker);
    let receiving = |dl: &Download| {
        dl.snapshot()
            .connections
            .iter()
            .filter(|c| matches!(c.status, sdl_engine::download::ConnStatus::Receiving))
            .count()
    };
    while receiving(&dl) < 2 {
        assert!(
            std::time::Instant::now() < deadline,
            "no second connection joined"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    s.set_faults(Faults::parse("rate=2M&max_conns=2").unwrap());
    let out = dl.wait().await.expect("download succeeds");
    let size = out.size;
    let mut want = vec![0; 8 << 20];
    content::fill(33, 0, &mut want);
    assert!(
        std::fs::read(&out.path).unwrap() == want,
        "content mismatch"
    );
    tokio::time::timeout(SETTLE, s.settled())
        .await
        .expect("every request ends");
    let log = s.log();
    assert_eq!(size, 8 << 20);
    let ours: Vec<_> = log.iter().filter(|e| e.path.contains("c.bin")).collect();
    assert!(
        ours.iter().any(|e| e.outcome == "fault:max_conns"),
        "the blocker held a slot"
    );
    // Retired, connection 2's half would wait for connection 1 to finish its own: sequential.
    let served: Vec<LogEntry> = ours
        .iter()
        .filter(|e| e.status != 503)
        .map(|e| (*e).clone())
        .collect();
    assert_eq!(
        max_concurrent(&served),
        2,
        "a second connection joined once the slot freed: {:?}",
        ours.iter()
            .map(|e| (e.status, e.t_start_ms, e.t_end_ms, &e.outcome))
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn slow_connections_reconnect_instead_of_holding_the_end() {
    // Every third request crawls at 1 KB/s. The other connections split such a request's part
    // and take its halves over, down to pieces too small to split again (64 KiB here): without
    // shedding, a slow request holds the end on such a piece for over a minute.
    let s = server("rate=8M&slow_every=3&slow_rate=1K").await;
    let opts = Options {
        min_split: 64 << 10,
        ..fast_opts()
    };
    let (log, size) = fetch(&s, "/gen/8M/slow.bin?seed=32", 32, opts).await;
    assert_eq!(size, 8 << 20);
    // Timed from each slow request's own start, not the download's (#201: on a starved CPU the
    // whole download took 8-25 s against an 8 s budget, and at 20 KB/s it took under 8 s without
    // shedding too). Shedding drops a slow request once 2 s have shown it slow (or lets it end
    // with under 2 s of its own pace left): about 2 s on an idle machine, up to 8 s on a starved
    // one. Without shedding the last ones run 64 s or more.
    let slow: Vec<_> = log
        .iter()
        .filter(|e| e.rate == Some(1024))
        .map(|e| (e.t_end_ms - e.t_start_ms, e.bytes_sent, e.body_len))
        .collect();
    assert!(!slow.is_empty(), "the fault was there");
    assert!(
        slow.iter().all(|(ms, ..)| *ms < 20_000),
        "a slow request held its piece (ms, sent, asked): {slow:?}"
    );
}

#[tokio::test]
async fn download_priority_adds_lanes_only_below_its_target() {
    use sdl_engine::download::DownloadPriority;

    let s = server("rate=2M").await;
    for (seed, size_mib, target, aggregate, expected_lanes) in [
        // Give both one-second ramp-up steps room before the download reaches its tail.
        (34, 32, 8 << 20, None, 4),
        (35, 16, 1 << 20, None, 2),
        (36, 16, 8 << 20, Some(9 << 20), 2),
    ] {
        let opts = Options {
            max_connections: 4,
            priority: Some(DownloadPriority {
                initial_connections: 2,
                target_bytes_per_second: target,
                aggregate_rate: aggregate
                    .map(|rate| std::sync::Arc::new(std::sync::atomic::AtomicU64::new(rate))),
            }),
            ..fast_opts()
        };
        let (log, size) = fetch(
            &s,
            &format!("/gen/{size_mib}M/priority.bin?seed={seed}"),
            seed,
            opts,
        )
        .await;
        assert_eq!(size, size_mib << 20);
        assert_eq!(
            max_concurrent(&log),
            expected_lanes,
            "priority target {target}, aggregate rate {aggregate:?}"
        );
        s.clear_log();
    }
}

#[tokio::test]
async fn stalled_range_retries_before_the_normal_read_timeout() {
    use std::time::Duration;

    let s = server("rate=8M&stall_at=6M").await;
    let dir = tempfile::tempdir().unwrap();
    let req = Request {
        url: s.url("/gen/8M/stalled.bin?seed=33").parse().unwrap(),
        headers: Default::default(),
        dest: Destination::Dir(dir.path().to_owned()),
    };
    let dl = Download::start(req, fast_opts());
    let out = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            // The first retry is immediate, so use the event log to observe it.
            if dl.snapshot().events.iter().any(|event| {
                event.text.contains("HTTP range stopped sending data")
                    && event.text.contains("retrying")
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        s.set_faults(Faults::parse("rate=8M").unwrap());
        dl.wait().await.unwrap()
    })
    .await
    .expect("range recovered before the ordinary 30-second read timeout");
    let mut expected = vec![0; 8 << 20];
    content::fill(33, 0, &mut expected);
    assert!(
        std::fs::read(&out.path).unwrap() == expected,
        "content mismatch"
    );
}

#[tokio::test]
async fn a_weak_etag_means_no_if_range() {
    let s = server("rate=4M&etag=weak").await;
    let (log, _) = fetch(&s, "/gen/4M?seed=20", 20, fast_opts()).await;
    assert!(log.iter().filter(|e| e.status == 206).count() > 1);
    assert!(
        log.iter().all(|e| e.if_range.is_none()),
        "neither the weak ETag nor the date behind it"
    );
}

#[tokio::test]
async fn per_node_etags_fall_back_to_the_date() {
    // Every answer carries a new ETag for the same file, as CDN nodes do.
    let s = server("rate=4M&etag=per-request").await;
    let (log, size) = fetch(&s, "/gen/8M?seed=21", 21, fast_opts()).await;
    assert_eq!(size, 8 << 20);
    assert!(
        log.iter().filter(|e| e.status == 206).count() > 1,
        "still segmented, not one connection"
    );
    assert!(
        log.iter()
            .any(|e| e.status == 206 && e.if_range.as_deref().is_some_and(|v| !v.starts_with('"'))),
        "validated with Last-Modified"
    );
}

#[tokio::test]
async fn sockets_are_reused_between_segments() {
    // Every other connection is slow: the fast ones finish early and take over the rest of the
    // slow ones' segments, on the keep-alive sockets they already have.
    let s = server("rate=4M&slow_every=2&slow_rate=512K").await;
    let opts = Options {
        max_connections: 4,
        ..fast_opts()
    };
    let (log, _) = fetch(&s, "/gen/8M?seed=18", 18, opts).await;
    let sockets: std::collections::HashSet<_> = log.iter().map(|e| e.peer).collect();
    assert!(
        log.iter().any(|e| e.conn_req > 1) && sockets.len() < log.len(),
        "{} sockets for {} requests",
        sockets.len(),
        log.len()
    );
}

#[tokio::test]
async fn survives_drops_and_503s() {
    let s = server("rate=8M&drop_after=300K&drop_every=3&fail_every=5").await;
    let (log, _) = fetch(&s, "/gen/6M?seed=2", 2, fast_opts()).await;
    assert!(log.iter().any(|e| e.outcome == "dropped"));
}

/// A server busy when the download starts (its first answers 503): the first request is retried
/// like any connection instead of failing the download (night e2e, 2026-10-30).
#[tokio::test]
async fn a_server_busy_at_the_start_is_retried() {
    let s = server("fail_first=3").await;
    let (log, _) = fetch(&s, "/gen/2M?seed=4", 4, fast_opts()).await;
    assert_eq!(
        log.iter()
            .filter(|e| e.outcome == "fault:fail_first")
            .count(),
        3
    );
}

/// A dead link still fails at once: only failures a later try may not have are retried.
#[tokio::test]
async fn a_dead_link_is_not_retried() {
    let s = server("").await;
    let dir = tempfile::tempdir().unwrap();
    let req = Request {
        url: s.url("/gen/not-a-size").parse().unwrap(),
        headers: Default::default(),
        dest: Destination::Dir(dir.path().to_owned()),
    };
    let err = Download::start(req, fast_opts()).wait().await.unwrap_err();
    assert!(err.to_string().contains("404"), "{err}");
    assert_eq!(s.log().len(), 1, "one request, no retries");
}

#[tokio::test]
async fn respects_server_connection_limit() {
    let s = server("rate=4M&max_conns=2").await;
    let (log, _) = fetch(&s, "/gen/4M?seed=3", 3, fast_opts()).await;
    assert!(log.iter().any(|e| e.outcome == "fault:max_conns"));
}

#[tokio::test]
async fn explicit_no_ranges_uses_only_the_original_get() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let data = std::sync::Arc::new(vec![b'x'; 3 << 20]);
    let served = data.clone();
    let requests = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hits = requests.clone();
    let server = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            hits.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let served = served.clone();
            tokio::spawn(async move {
                let mut header = Vec::new();
                while !header.ends_with(b"\r\n\r\n") {
                    let Ok(b) = socket.read_u8().await else {
                        return;
                    };
                    header.push(b);
                }
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nAccept-Ranges: none\r\nConnection: close\r\n\r\n",
                    served.len()
                );
                if socket.write_all(response.as_bytes()).await.is_err() {
                    return;
                }
                // Give any extra range workers time to connect before the original GET finishes.
                tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                let _ = socket.write_all(&served).await;
            });
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let request = Request {
        url: format!("http://{addr}/file.bin").parse().unwrap(),
        headers: Default::default(),
        dest: Destination::Dir(dir.path().to_owned()),
    };
    let download = Download::start(request, fast_opts());
    let outcome = download.wait().await.unwrap();
    server.abort();
    assert_eq!(std::fs::read(outcome.path).unwrap(), *data);
    assert_eq!(requests.load(std::sync::atomic::Ordering::Relaxed), 1);
}

#[tokio::test]
async fn no_range_server_uses_one_connection() {
    // Rate-limited: unlimited, the 200 sent to a range attempt can fit whole into the socket
    // buffers before the engine drops it, and the server logs it complete (macOS runners). The
    // byte at 2 MiB is held back until the engine knows the server has no ranges, so the range
    // attempts always come while the probe is still streaming, however busy the machine (#136).
    let s = server("no_range=true&rate=8M&stall_at=2M").await;
    let dir = tempfile::tempdir().unwrap();
    let req = Request {
        url: s.url("/gen/3M?seed=4").parse().unwrap(),
        headers: Default::default(),
        dest: Destination::Dir(dir.path().to_owned()),
    };
    let dl = Download::start(req, fast_opts());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while dl.snapshot().resumable != Some(false) {
        assert!(
            std::time::Instant::now() < deadline,
            "never learned the server has no ranges"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    s.set_faults(Faults::parse("no_range=true&rate=8M").unwrap());
    let out = dl.wait().await.expect("download succeeds");
    let size = out.size;
    let mut want = vec![0; 3 << 20];
    content::fill(4, 0, &mut want);
    assert!(
        std::fs::read(&out.path).unwrap() == want,
        "content mismatch"
    );
    tokio::time::timeout(SETTLE, s.settled())
        .await
        .expect("every request ends");
    let log = s.log();
    assert_eq!(size, 3 << 20);
    // Like IDM (lab S6): range attempts get 200 and are dropped; the probe finishes alone.
    let complete: Vec<_> = log.iter().filter(|e| e.outcome == "complete").collect();
    let requests: Vec<_> = log
        .iter()
        .map(|e| {
            (
                e.range.clone(),
                e.outcome.clone(),
                e.bytes_sent,
                e.t_start_ms,
                e.t_end_ms,
            )
        })
        .collect();
    assert_eq!(complete.len(), 1, "{requests:#?}");
    assert_eq!(complete[0].range, None, "the probe is a plain GET");
}

/// Part of #136: a server without ranges sends the file once, even when the range attempts are
/// answered after the probe's plain GET has run on (a busy machine): every part is taken by the
/// probe, none is fetched again by a fresh start on one connection.
#[tokio::test]
async fn a_server_without_ranges_sends_the_file_once() {
    // The probe takes about 375 ms; every range attempt is answered after 300 ms, so the first
    // answers come while it runs and a retry's after it has ended. The range attempts' answers
    // (the whole file, which the engine drops at their headers) come at 32 KB/s: at the probe's
    // 8 MB/s the server filled each one's socket (1.3 MiB on Windows) before a starved CPU had
    // dropped them, and 7 of them made 12.8 MB served for 3 MiB (#201).
    let s = server("no_range=true&rate=8M&range_latency_ms=300&range_rate=32K").await;
    let (log, size) = fetch(&s, "/gen/3M?seed=41", 41, fast_opts()).await;
    assert_eq!(size, 3 << 20);
    let sent: u64 = log.iter().map(|e| e.bytes_sent).sum();
    let requests: Vec<_> = log
        .iter()
        .map(|e| (e.range.clone(), e.outcome.clone(), e.bytes_sent))
        .collect();
    // One plain GET, the probe: no start over on one connection. The bytes served beyond the
    // file are what the server had written into the range attempts' sockets when the engine
    // dropped them (32 KB a second each); a second copy would double them.
    assert_eq!(
        log.iter().filter(|e| e.range.is_none()).count(),
        1,
        "{requests:#?}"
    );
    assert!(
        sent < 2 * size,
        "{sent} bytes served for a {size}-byte file: {requests:#?}"
    );
    assert_eq!(
        log.iter().filter(|e| e.outcome == "complete").count(),
        1,
        "{requests:#?}"
    );
}

/// A CDN whose edges sometimes ignore ranges, with the same file and the same ETag: a full
/// answer to a range request is retried, and the download stays on several connections (#136:
/// telling it from a server without ranges must not cost it its speed). `every` = 2: the very
/// first range request is the one answered in full; 3: one in three.
async fn a_cdn_ignoring_ranges_now_and_then(every: u32, seed: u64) {
    let s = server(&format!("rate=2M&no_range_every={every}")).await;
    let path = format!("/gen/8M/cdn.bin?seed={seed}");
    let (log, size) = fetch(&s, &path, seed, fast_opts()).await;
    assert_eq!(size, 8 << 20);
    let ranged: Vec<LogEntry> = log.iter().filter(|e| e.status == 206).cloned().collect();
    assert!(
        max_concurrent(&ranged) >= 2,
        "one connection only: {:?}",
        log.iter()
            .map(|e| (e.range.clone(), e.status, e.outcome.clone()))
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn a_cdn_ignoring_the_first_range_stays_segmented() {
    a_cdn_ignoring_ranges_now_and_then(2, 44).await;
}

#[tokio::test]
async fn a_cdn_ignoring_one_range_in_three_stays_segmented() {
    a_cdn_ignoring_ranges_now_and_then(3, 45).await;
}

#[tokio::test]
async fn probe_is_a_plain_get() {
    let s = server("rate=4M").await;
    let (log, _) = fetch(&s, "/gen/2M?seed=6", 6, fast_opts()).await;
    assert_eq!(log.iter().filter(|e| e.range.is_none()).count(), 1);
    assert!(
        log.iter()
            .all(|e| e.user_agent.as_deref() == Some(sdl_engine::download::DEFAULT_USER_AGENT))
    );
}

#[tokio::test]
async fn tiny_file_is_not_split() {
    let s = server("").await;
    let (log, _) = fetch(&s, "/gen/16K?seed=5", 5, fast_opts()).await;
    assert_eq!(log.iter().filter(|e| e.bytes_sent > 0).count(), 1);
}

/// Start a download, cancel it once some data is on disk; returns (dir, state file). The server
/// holds the byte at 4 MiB back meanwhile, so the download can't finish before it is stopped
/// however busy the machine (#123: on a slow CI runner the whole file could arrive before the
/// stop). On return the server's faults are as before and every request of the stopped
/// download is in its log.
async fn paused(s: &LabServer, path: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let faults = s.faults();
    s.set_faults(Faults {
        stall_at: Some(4 << 20),
        ..faults.clone()
    });
    let dir = tempfile::tempdir().unwrap();
    let req = Request {
        url: s.url(path).parse().unwrap(),
        headers: Default::default(),
        dest: Destination::Dir(dir.path().to_owned()),
    };
    let opts = Options {
        save_interval: std::time::Duration::from_millis(100),
        ..fast_opts()
    };
    let dl = Download::start(req, opts);
    // Wait for the real condition (not a fixed time: a busy machine is slower): the probe is
    // done and a MiB is in (the server holds back only what follows its stall point).
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let file = loop {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let snap = dl.snapshot();
        if let Some(f) = snap.file.filter(|_| snap.downloaded >= 1 << 20) {
            break f;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the download never started"
        );
    };
    dl.cancel();
    let stopped = dl.wait().await;
    assert!(
        matches!(stopped, Err(sdl_engine::Error::Cancelled)),
        "{:?}",
        stopped.map(|o| o.size)
    );
    // The held-back responses go on (into connections the download closed), and end.
    s.set_faults(faults);
    tokio::time::timeout(SETTLE, s.settled())
        .await
        .expect("the stopped download's requests end");
    (dir, sdl_engine::state::state_path(&file))
}

/// Bytes of `range` (a `Range` header, `bytes=a-b`; none: the whole file) that the saved
/// segments say were already on disk: outside every segment's part still to fetch.
fn on_disk(range: Option<&str>, saved: &sdl_engine::state::ResumeState) -> u64 {
    let (from, to) = match range.and_then(|r| r.strip_prefix("bytes=")?.split_once('-')) {
        Some((a, b)) => (
            a.parse::<u64>().unwrap(),
            b.parse::<u64>().map_or(saved.size, |b| b + 1),
        ),
        None => (0, saved.size),
    };
    let to_fetch: u64 = saved
        .segments
        .iter()
        .map(|g| to.min(g.end).saturating_sub(from.max(g.cursor)))
        .sum();
    (to - from) - to_fetch
}

/// Watch `dl` to its end: the file its view last named, and the path it reports. The view is what
/// the app's row follows.
async fn view_and_outcome(dl: Download) -> (Option<std::path::PathBuf>, std::path::PathBuf) {
    let until = std::time::Instant::now() + SETTLE;
    let file = loop {
        let v = dl.snapshot();
        if v.state == sdl_engine::download::State::Done {
            break v.file;
        }
        assert!(
            !matches!(
                v.state,
                sdl_engine::download::State::Failed | sdl_engine::download::State::Cancelled
            ),
            "{:?}",
            v.error
        );
        assert!(std::time::Instant::now() < until, "no end: {:?}", v.state);
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    };
    (file, dl.wait().await.unwrap().path)
}

/// #442: a file took the destination while the download ran, so it was saved under the next
/// number. The view says that name (the row used to keep the old one and open the other file).
#[tokio::test]
async fn the_view_names_the_file_when_its_place_was_taken_meanwhile() {
    // Several connections, and one connection on a server that refuses ranges.
    for query in ["seed=11&rate=4M", "seed=12&rate=4M&no_range=true"] {
        let s = server("").await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("master.mp4");
        let dl = Download::start(
            Request {
                url: s
                    .url(&format!("/gen/2M/master.mp4?{query}"))
                    .parse()
                    .unwrap(),
                headers: Default::default(),
                dest: Destination::File(dest.clone()),
            },
            fast_opts(),
        );
        // Another program's file, once the download is under way.
        while dl.snapshot().file.is_none() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        std::fs::write(&dest, b"someone else's").unwrap();
        let (file, path) = view_and_outcome(dl).await;
        assert_eq!(path, dir.path().join("master (1).mp4"), "{query}");
        assert_eq!(file.as_deref(), Some(path.as_path()), "{query}");
        assert_eq!(std::fs::read(&dest).unwrap(), b"someone else's");
    }
}

/// The same for a resumed download: the row follows, and the resume itself still works.
#[tokio::test]
async fn the_view_names_the_file_when_a_resume_finds_its_place_taken() {
    let s = server("rate=1M").await;
    let (dir, state) = paused(&s, "/gen/8M/master.mp4?seed=13").await;
    let dest = sdl_engine::state::ResumeState::load(&state).unwrap().dest;
    std::fs::write(&dest, b"someone else's").unwrap();
    s.set_faults(Faults::default());
    let dl = Download::resume(state.clone(), Default::default(), fast_opts()).unwrap();
    let (file, path) = view_and_outcome(dl).await;
    assert_eq!(path.parent(), Some(dir.path()));
    assert_ne!(path, dest);
    assert_eq!(file.as_deref(), Some(path.as_path()));
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 8 << 20);
    assert!(!state.exists(), "state file removed on completion");
    assert_eq!(std::fs::read(&dest).unwrap(), b"someone else's");
}

#[tokio::test]
async fn pause_and_resume_continues_where_it_stopped() {
    let s = server("rate=1M").await;
    let (_dir, state) = paused(&s, "/gen/8M/r.bin?seed=7").await;
    let saved = sdl_engine::state::ResumeState::load(&state).unwrap();
    let before = saved.downloaded();
    assert!(
        before > 0 && before < 8 << 20,
        "partial progress saved: {before}"
    );
    // Every request of the stopped download is in the log (`paused`): only the resume's follow.
    s.clear_log();

    let out = Download::resume(state.clone(), Default::default(), fast_opts())
        .unwrap()
        .wait()
        .await
        .unwrap();
    let data = std::fs::read(&out.path).unwrap();
    let mut want = vec![0; 8 << 20];
    content::fill(7, 0, &mut want);
    assert!(data == want, "content mismatch after resume");
    assert!(!state.exists(), "state file removed on completion");
    tokio::time::timeout(SETTLE, s.settled())
        .await
        .expect("the resume's requests end");
    // Nothing that was on disk is asked for again, but for the few bytes before each part that
    // a connection re-reads to check the file is the same (verify_overlap). How much of the
    // rest comes twice depends on timing (a part split while its bytes are on the way), so a
    // total would be flaky on a busy machine (#123).
    let overlap = fast_opts().verify_overlap;
    for e in s.log() {
        assert!(
            on_disk(e.range.as_deref(), &saved) <= overlap,
            "the resume asked again for data it had: {:?} ({} on disk)",
            e.range,
            on_disk(e.range.as_deref(), &saved)
        );
    }
    assert!(!s.log().is_empty());
    assert!(
        s.log().iter().all(|e| e.if_range.is_some()),
        "resume validates with If-Range"
    );
}

#[tokio::test]
async fn resume_detects_changed_file() {
    let s = server("rate=1M").await;
    let (_dir, state) = paused(&s, "/gen/8M?seed=8").await;
    // Pretend the data so far was fetched under another version of the file (another ETag
    // and date; another ETag alone is what CDN nodes do — see per_node_etags_...).
    let mut saved = sdl_engine::state::ResumeState::load(&state).unwrap();
    saved.validators.etag = Some("\"another-version\"".into());
    saved.validators.last_modified = Some("Wed, 21 Oct 2015 07:28:00 GMT".into());
    std::fs::write(&state, serde_json::to_vec(&saved).unwrap()).unwrap();
    let err = Download::resume(state, Default::default(), fast_opts())
        .unwrap()
        .wait()
        .await
        .unwrap_err();
    assert!(matches!(err, sdl_engine::Error::FileChanged), "{err}");
}

/// Pause, then drop the saved validator (a server without ETag/Last-Modified): the resume can
/// only notice a changed file through the overlap check.
async fn paused_without_validator(
    s: &LabServer,
    path: &str,
) -> (tempfile::TempDir, std::path::PathBuf) {
    let (dir, state) = paused(s, path).await;
    let mut saved = sdl_engine::state::ResumeState::load(&state).unwrap();
    saved.validators = Default::default();
    std::fs::write(&state, serde_json::to_vec(&saved).unwrap()).unwrap();
    (dir, state)
}

#[tokio::test]
async fn resume_without_validator_checks_overlap_and_completes() {
    let s = server("rate=1M").await;
    let (_dir, state) = paused_without_validator(&s, "/gen/8M/o.bin?seed=11").await;
    s.clear_log();
    let out = Download::resume(state, Default::default(), fast_opts())
        .unwrap()
        .wait()
        .await
        .unwrap();
    let mut want = vec![0; 8 << 20];
    content::fill(11, 0, &mut want);
    assert!(
        std::fs::read(&out.path).unwrap() == want,
        "content mismatch"
    );
}

#[tokio::test]
async fn resume_overlap_check_detects_changed_data() {
    let s = server("rate=1M").await;
    let (_dir, state) = paused_without_validator(&s, "/gen/8M/c.bin?seed=12").await;
    // Make the data on disk differ from the server's just before every resume point, as if
    // the file had changed on the server since.
    let mut saved = sdl_engine::state::ResumeState::load(&state).unwrap();
    let part = sdl_engine::naming::part_path(&saved.dest);
    let mut bytes = std::fs::read(&part).unwrap();
    // Every part with data resumes inside it: a finished one is saved as half done (its data is
    // on disk all the same). Which parts are under way when the download stops depends on the
    // machine's speed (#123: on a busy one only the first connection had any).
    for seg in &mut saved.segments {
        if seg.cursor == seg.end && seg.end - seg.start > 4096 {
            seg.cursor = seg.start + (seg.end - seg.start) / 2;
        }
    }
    std::fs::write(&state, serde_json::to_vec(&saved).unwrap()).unwrap();
    let mut flipped = 0;
    for seg in &saved.segments {
        if seg.cursor > seg.start && seg.cursor < seg.end {
            bytes[seg.cursor as usize - 1] ^= 0xff;
            flipped += 1;
        }
    }
    assert!(flipped > 0, "some segment was partly downloaded");
    std::fs::write(&part, bytes).unwrap();
    let err = Download::resume(state, Default::default(), fast_opts())
        .unwrap()
        .wait()
        .await
        .unwrap_err();
    assert!(matches!(err, sdl_engine::Error::FileChanged), "{err}");
}

#[tokio::test]
async fn cookies_do_not_follow_a_cross_host_redirect() {
    let s = server("").await;
    let port = s.addr().port();
    // 127.0.0.1 redirects to localhost: another host, as when a site hands off to a CDN.
    let target = format!("http://localhost:{port}/gen/2M/r.bin?seed=3");
    let path = format!(
        "/redirect?to={}",
        target
            .replace(':', "%3A")
            .replace('/', "%2F")
            .replace('?', "%3F")
            .replace('=', "%3D")
    );
    let dir = tempfile::tempdir().unwrap();
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(reqwest::header::COOKIE, "sid=secret".parse().unwrap());
    let req = Request {
        url: s.url(&path).parse().unwrap(),
        headers,
        dest: Destination::Dir(dir.path().to_owned()),
    };
    let out = Download::start(req, fast_opts()).wait().await.unwrap();
    let mut want = vec![0; 2 << 20];
    content::fill(3, 0, &mut want);
    assert!(
        std::fs::read(&out.path).unwrap() == want,
        "content mismatch"
    );
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let log = s.log();
    assert!(!log.is_empty());
    assert!(
        log.iter().all(|e| e.cookie.is_none()),
        "the cookie for 127.0.0.1 reached localhost: {:?}",
        log.iter().map(|e| &e.cookie).collect::<Vec<_>>()
    );
}

/// `/redirect?to=<target>` with the target percent-encoded.
fn redirect_path(target: &str) -> String {
    let enc: String = target
        .chars()
        .map(|c| match c {
            ':' => "%3A".to_owned(),
            '/' => "%2F".to_owned(),
            '?' => "%3F".to_owned(),
            '=' => "%3D".to_owned(),
            '&' => "%26".to_owned(),
            c => c.to_string(),
        })
        .collect();
    format!("/redirect?to={enc}")
}

/// Every kind of redirect in one chain (#28): 301, 307, a page with a meta refresh (and a wait),
/// 308, then a page with a `Refresh` header that sets a cookie, and the file; named by its own
/// address, its wait kept, the cookie on every connection.
#[tokio::test]
async fn every_kind_of_redirect_is_followed() {
    let s = server("").await;
    let enc = |u: &str| url::form_urlencoded::byte_serialize(u.as_bytes()).collect::<String>();
    let file = s.url("/gen/8M/the-real-name.bin?seed=31");
    let header_page = s.url(&format!(
        "/hop?how=header&cookie={}&to={}",
        enc("step=2"),
        enc(&file)
    ));
    let to_header_page = s.url(&format!("/redirect?code=308&to={}", enc(&header_page)));
    let meta_page = s.url(&format!("/hop?how=meta&wait=1&to={}", enc(&to_header_page)));
    let to_meta_page = s.url(&format!("/redirect?code=307&to={}", enc(&meta_page)));
    let start = format!("/redirect?code=301&to={}", enc(&to_meta_page));

    let dir = tempfile::tempdir().unwrap();
    let req = Request {
        url: s.url(&start).parse().unwrap(),
        headers: Default::default(),
        dest: Destination::Dir(dir.path().to_owned()),
    };
    let started = std::time::Instant::now();
    let out = Download::start(req, fast_opts()).wait().await.unwrap();
    // The meta page's 1-second wait was kept.
    assert!(started.elapsed() >= std::time::Duration::from_secs(1));
    assert_eq!(out.path.file_name().unwrap(), "the-real-name.bin");
    let mut want = vec![0; 8 << 20];
    content::fill(31, 0, &mut want);
    assert!(
        std::fs::read(&out.path).unwrap() == want,
        "content mismatch"
    );
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let log = s.log();
    // Several connections fetched the file, every one with the page's cookie.
    assert!(log.len() > 1, "one connection only: {}", log.len());
    assert!(
        log.iter().all(|e| e.cookie.as_deref() == Some("step=2")),
        "the page's cookie went on to the file: {:?}",
        log.iter().map(|e| &e.cookie).collect::<Vec<_>>()
    );
}

/// A web page that leads nowhere is the download itself, asked for again after the look.
#[tokio::test]
async fn a_plain_web_page_is_still_downloaded() {
    let s = server("").await;
    let dir = tempfile::tempdir().unwrap();
    let req = Request {
        url: s.url("/gen/8K/page.html?seed=32").parse().unwrap(),
        headers: Default::default(),
        dest: Destination::Dir(dir.path().to_owned()),
    };
    let out = Download::start(req, fast_opts()).wait().await.unwrap();
    assert_eq!(out.size, 8 << 10);
}

#[tokio::test]
async fn signed_links_that_expire_while_downloading_are_refreshed() {
    // Each redirect hands out a link good for 4 requests; connections drop every 256 KB, so they
    // keep asking for new ranges after their link expired. Counted in requests, not time (#201:
    // a link valid for 400 ms could expire on a starved CPU before the refresh that asked for it
    // had used it, and the download failed with LinkExpired).
    let s = server("rate=1M&drop_after=256K").await;
    let target = s.url("/gen/4M/signed.bin?seed=23");
    let path = format!("{}&uses=4", redirect_path(&target));
    let opts = Options {
        max_connections: 4,
        ..fast_opts()
    };
    let (log, size) = fetch(&s, &path, 23, opts).await;
    assert_eq!(size, 4 << 20);
    assert!(
        log.iter().any(|e| e.outcome == "expired"),
        "a link expired during the download"
    );
}

#[tokio::test]
async fn guarded_signed_links_keep_checked_refresh_and_normal_resume() {
    let s = server("rate=1M&drop_after=256K").await;
    let target = s.url("/gen/4M/guarded-signed.bin?seed=23");
    let path = format!("{}&uses=4", redirect_path(&target));
    let origin = url::Url::parse(&target)
        .unwrap()
        .origin()
        .ascii_serialization();
    let opts = Options {
        max_connections: 4,
        capture_guard: Some(sdl_engine::crawl_fetch::CaptureGuard(std::sync::Arc::new(
            sdl_engine::crawl_fetch::NetworkAccess::with_private_origin(origin.clone())
                .restrict([origin].into()),
        ))),
        ..fast_opts()
    };
    let (log, size) = fetch(&s, &path, 23, opts).await;
    assert_eq!(size, 4 << 20);
    assert!(log.iter().any(|e| e.outcome == "expired"));
}

#[tokio::test]
async fn a_link_that_cannot_be_refreshed_reports_link_expired() {
    let s = server("rate=1M").await;
    let target = s.url("/gen/8M/x.bin?seed=24");
    let (_dir, state) = paused(&s, &redirect_path(&target)).await;
    // The stored link has expired and the original address is gone too.
    let mut saved = sdl_engine::state::ResumeState::load(&state).unwrap();
    saved.final_url = format!("{target}&expires=1").parse().unwrap();
    saved.url = s.url("/gone").parse().unwrap();
    std::fs::write(&state, serde_json::to_vec(&saved).unwrap()).unwrap();
    let err = Download::resume(state.clone(), Default::default(), fast_opts())
        .unwrap()
        .wait()
        .await
        .unwrap_err();
    assert!(matches!(err, sdl_engine::Error::LinkExpired), "{err}");
    assert!(state.exists(), "the data is kept for a fresh address");
}

#[tokio::test]
async fn resume_follows_the_original_address_when_the_redirected_one_expired() {
    let s = server("rate=1M").await;
    let target = s.url("/gen/8M/e.bin?seed=14");
    let (_dir, state) = paused(&s, &redirect_path(&target)).await;
    // The signed CDN link has expired: the stored final address now answers 404.
    let mut saved = sdl_engine::state::ResumeState::load(&state).unwrap();
    assert_ne!(saved.url, saved.final_url, "the download was redirected");
    saved.final_url = s.url("/expired-link").parse().unwrap();
    std::fs::write(&state, serde_json::to_vec(&saved).unwrap()).unwrap();
    let out = Download::resume(state, Default::default(), fast_opts())
        .unwrap()
        .wait()
        .await
        .expect("resumed from the refreshed address");
    let mut want = vec![0; 8 << 20];
    content::fill(14, 0, &mut want);
    assert!(
        std::fs::read(&out.path).unwrap() == want,
        "content mismatch"
    );
}

#[tokio::test]
async fn a_dead_link_fails_fast_instead_of_retrying() {
    let s = server("rate=1M").await;
    let (_dir, state) = paused(&s, "/gen/8M/d.bin?seed=15").await;
    // The address now answers 404 (and there is no other address to fall back to); the server
    // logs it ("gone" is no size).
    let mut saved = sdl_engine::state::ResumeState::load(&state).unwrap();
    let gone: url::Url = s.url("/gen/gone/d.bin").parse().unwrap();
    saved.url = gone.clone();
    saved.final_url = gone;
    std::fs::write(&state, serde_json::to_vec(&saved).unwrap()).unwrap();
    s.clear_log();
    // Default options: a retry would wait 1 s first, then longer.
    let err = Download::resume(state, Default::default(), Options::default())
        .unwrap()
        .wait()
        .await
        .unwrap_err();
    assert!(
        matches!(err, sdl_engine::Error::Status(s) if s.as_u16() == 404),
        "{err}"
    );
    asked_once(&s).await;
}

/// Every request the server got since its log was cleared asks for another part: nothing was
/// asked again, so nothing was retried. Counted, not timed (#201: a 3 s budget, against the 1 s
/// a first retry waits, failed on a starved CPU).
async fn asked_once(s: &LabServer) {
    tokio::time::timeout(SETTLE, s.settled())
        .await
        .expect("every request ends");
    let log = s.log();
    let asked: Vec<_> = log
        .iter()
        .map(|e| (e.range.clone(), e.status, e.outcome.clone()))
        .collect();
    let mut ranges: Vec<_> = log.iter().map(|e| e.range.clone()).collect();
    ranges.sort();
    ranges.dedup();
    assert!(!log.is_empty(), "nothing was asked");
    assert_eq!(ranges.len(), log.len(), "a part was asked again: {asked:?}");
}

/// Point a paused download's state at its own address plus the fault overrides `faults`.
fn with_faults(state: &std::path::Path, faults: &str) {
    let mut saved = sdl_engine::state::ResumeState::load(state).unwrap();
    for url in [&mut saved.url, &mut saved.final_url] {
        let q = format!("{}&{faults}", url.query().unwrap_or(""));
        url.set_query(Some(&q));
    }
    std::fs::write(state, serde_json::to_vec(&saved).unwrap()).unwrap();
}

#[tokio::test]
async fn a_web_page_instead_of_the_file_stops_the_resume() {
    let s = server("rate=1M").await;
    let (_dir, state) = paused(&s, "/gen/8M/w.bin?seed=16").await;
    // The link now leads to a sign-in page.
    with_faults(&state, "html=true");
    s.clear_log();
    // Default options: a retry would wait 1 s first, then longer.
    let err = Download::resume(state.clone(), Default::default(), Options::default())
        .unwrap()
        .wait()
        .await
        .unwrap_err();
    assert!(matches!(err, sdl_engine::Error::GotWebPage), "{err}");
    asked_once(&s).await;
    assert!(state.exists(), "the data is kept for a later resume");
}

#[tokio::test]
async fn a_server_that_sometimes_ignores_ranges_still_completes() {
    let s = server("rate=1M").await;
    let (_dir, state) = paused(&s, "/gen/8M/r.bin?seed=17").await;
    // Every other request is answered in full (same file, same validator): not a changed file.
    with_faults(&state, "no_range_every=2");
    let out = Download::resume(state, Default::default(), fast_opts())
        .unwrap()
        .wait()
        .await
        .expect("completes");
    let mut want = vec![0; 8 << 20];
    content::fill(17, 0, &mut want);
    assert!(
        std::fs::read(&out.path).unwrap() == want,
        "content mismatch"
    );
}

#[tokio::test]
async fn a_missing_folder_is_reported_and_nothing_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let gone = dir.path().join("unplugged");
    let err = Download::resume(gone.join("a.bin.sdl.json"), Default::default(), fast_opts())
        .err()
        .expect("refused");
    assert!(
        matches!(&err, sdl_engine::Error::DestinationUnavailable(p) if *p == gone),
        "{err}"
    );
}

#[cfg(windows)]
#[tokio::test]
async fn a_path_too_long_for_windows_is_refused_before_anything_is_created() {
    let s = server("").await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join(format!("{}.bin", "n".repeat(250)));
    let req = Request {
        url: s.url("/gen/64K/x.bin").parse().unwrap(),
        headers: Default::default(),
        dest: Destination::File(dest),
    };
    let err = Download::start(req, fast_opts()).wait().await.unwrap_err();
    assert!(matches!(err, sdl_engine::Error::PathTooLong(_)), "{err}");
    assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());
}

#[tokio::test]
async fn a_file_bigger_than_the_drive_is_refused_before_it_starts() {
    let s = server("").await;
    let dir = tempfile::tempdir().unwrap();
    // 1 PiB: no test machine has that free.
    let req = Request {
        url: s.url("/gen/1125899906842624/huge.bin").parse().unwrap(),
        headers: Default::default(),
        dest: Destination::Dir(dir.path().to_owned()),
    };
    let err = Download::start(req, fast_opts()).wait().await.unwrap_err();
    assert!(matches!(err, sdl_engine::Error::NoSpace { .. }), "{err}");
    assert!(
        std::fs::read_dir(dir.path()).unwrap().next().is_none(),
        "nothing is left behind"
    );
}

#[tokio::test]
async fn cookies_are_sent_to_their_own_host() {
    let s = server("").await;
    let dir = tempfile::tempdir().unwrap();
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(reqwest::header::COOKIE, "sid=secret".parse().unwrap());
    let req = Request {
        url: s.url("/gen/2M/c.bin?seed=4").parse().unwrap(),
        headers,
        dest: Destination::Dir(dir.path().to_owned()),
    };
    Download::start(req, fast_opts()).wait().await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(
        s.log()
            .iter()
            .all(|e| e.cookie.as_deref() == Some("sid=secret"))
    );
}

#[tokio::test]
async fn a_download_completing_during_a_progress_save_finishes() {
    // #116: progress saved every millisecond, so one is under way (flushing the part file) as
    // the last bytes arrive. The download must wait for it, then finish: no "part file still
    // in use", and no progress file written beside the finished file afterwards (#106).
    let s = server("rate=4M").await;
    let dir = tempfile::tempdir().unwrap();
    let req = Request {
        url: s.url("/gen/8M/s.bin?seed=34").parse().unwrap(),
        headers: Default::default(),
        dest: Destination::Dir(dir.path().to_owned()),
    };
    let opts = Options {
        save_interval: std::time::Duration::from_millis(1),
        ..fast_opts()
    };
    let out = Download::start(req, opts).wait().await.expect("finished");
    assert_eq!(std::fs::metadata(&out.path).unwrap().len(), 8 << 20);
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(
        !sdl_engine::state::state_path(&out.path).exists(),
        "no progress file beside the finished file"
    );
}

#[tokio::test]
async fn crash_after_the_final_rename_completes_on_resume() {
    let s = server("rate=1M").await;
    let (_dir, state) = paused(&s, "/gen/8M/f.bin?seed=13").await;
    // Simulate a crash right after the part file was renamed, before the state was removed.
    let saved = sdl_engine::state::ResumeState::load(&state).unwrap();
    std::fs::rename(sdl_engine::naming::part_path(&saved.dest), &saved.dest).unwrap();
    let out = Download::resume(state.clone(), Default::default(), fast_opts())
        .unwrap()
        .wait()
        .await
        .expect("recognised as complete");
    assert_eq!(out.path, saved.dest);
    assert!(!state.exists(), "state removed");
}

#[tokio::test]
async fn resume_rejects_damaged_part_file() {
    let s = server("rate=1M").await;
    let (_dir, state) = paused(&s, "/gen/8M?seed=9").await;
    let saved = sdl_engine::state::ResumeState::load(&state).unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(sdl_engine::naming::part_path(&saved.dest))
        .unwrap()
        .set_len(10)
        .unwrap();
    let err = Download::resume(state, Default::default(), fast_opts())
        .unwrap()
        .wait()
        .await
        .unwrap_err();
    assert!(matches!(err, sdl_engine::Error::BadState(_)), "{err}");
}

#[tokio::test]
async fn changed_file_fails() {
    // Requests 1–4 see the original validators (probe + 3 range answers confirm ranges);
    // from request 5 on the file has "changed", so If-Range yields 200.
    let s = server("rate=2M&etag_change_every=5").await;
    let dir = tempfile::tempdir().unwrap();
    let req = Request {
        url: s.url("/gen/4M").parse().unwrap(),
        headers: Default::default(),
        dest: Destination::Dir(dir.path().to_owned()),
    };
    let err = Download::start(req, fast_opts()).wait().await.unwrap_err();
    assert!(matches!(err, sdl_engine::Error::FileChanged), "{err}");
}

#[tokio::test]
async fn speed_limit_caps_the_whole_download() {
    // 8 connections, but the limit is per download (IDM: "for one file").
    let s = server("").await;
    // The download alone is timed, not the wait for the server's log (#201: `fetch` waits for
    // it, which a starved CPU stretched to seconds).
    let timed = |path: &str, seed: u64, opts: Options| {
        let dir = tempfile::tempdir().unwrap();
        let req = Request {
            url: s.url(path).parse().unwrap(),
            headers: Default::default(),
            dest: Destination::Dir(dir.path().to_owned()),
        };
        async move {
            let started = std::time::Instant::now();
            let out = Download::start(req, opts)
                .wait()
                .await
                .expect("download succeeds");
            let secs = started.elapsed().as_secs_f64();
            let mut want = vec![0; 2 << 20];
            content::fill(seed, 0, &mut want);
            assert!(
                std::fs::read(&out.path).unwrap() == want,
                "content mismatch"
            );
            drop(dir);
            secs
        }
    };
    // At the same time, a yardstick: the same 2 MiB at 1 MiB/s, paced by the server on one
    // connection, with no limit of ours. It takes 2 s on an idle machine, and as long as the
    // machine makes it on a busy one.
    // An unlimited global cap beside the limit counts the bytes the connections pay for.
    let paid = std::sync::Arc::new(sdl_engine::limiter::Limiter::new(None));
    let limited = Options {
        speed_limit: Some(1 << 20),
        global: Some(paid.clone()),
        ..fast_opts()
    };
    let one = Options {
        max_connections: 1,
        ..fast_opts()
    };
    let (secs, paced) = tokio::join!(
        timed("/gen/2M/limited.bin?seed=12", 12, limited),
        timed("/gen/2M/paced.bin?seed=13&rate=1M", 13, one),
    );
    // At least the time the limit allows: the budget builds up from the download's start, so
    // 2 MiB can't come in under 2 s (without the limit: well under a second).
    assert!(secs >= 1.9, "2 MB at 1 MB/s took {secs:.2}s");
    // Every byte kept was paid for once: no byte waits for the limit twice (or for bytes thrown
    // away), whatever the machine's speed.
    assert_eq!(paid.taken(), 2 << 20, "bytes paid for");
    // The upper bound only catches a limit far too strict: 5 times the yardstick, about 10 s on
    // an idle machine (#201: a fixed 6 s failed on a starved CPU or a busy CI runner, which took
    // 6-17 s; there the limited download took up to 3.9 times as long as the yardstick).
    assert!(
        secs < 5.0 * paced,
        "2 MB at 1 MB/s took {secs:.2}s (paced by the server: {paced:.2}s)"
    );
}

#[tokio::test]
async fn downloads_share_only_their_own_queue_budget() {
    use sdl_engine::limiter::Limiter;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    let s = server("").await;
    let shared = Arc::new(Limiter::new(Some(512 << 10)));
    let other = Arc::new(Limiter::new(Some(64 << 20)));
    let global = Arc::new(Limiter::new(None));
    let opts = |queue_limit, max_connections| Options {
        speed_limit: Some(32 << 20),
        global: Some(global.clone()),
        queue_limit: Some(queue_limit),
        max_connections,
        ..fast_opts()
    };
    let started = Instant::now();
    let (a, b, c) = tokio::join!(
        fetch(&s, "/gen/512K/a.bin?seed=1", 1, opts(shared.clone(), 8)),
        fetch(
            &s,
            "/gen/512K/b.bin?seed=2&no_range=true",
            2,
            opts(shared.clone(), 1),
        ),
        fetch(&s, "/gen/512K/c.bin?seed=3", 3, opts(other.clone(), 1)),
    );
    assert_eq!(shared.taken(), a.1 + b.1);
    assert_eq!(other.taken(), c.1);
    assert_eq!(global.taken(), a.1 + b.1 + c.1);
    assert!(started.elapsed() >= Duration::from_millis(1900));
}

#[tokio::test]
async fn a_queue_change_releases_an_in_flight_throttle_wait() {
    use sdl_engine::limiter::Limiter;
    use std::sync::Arc;
    use std::time::Duration;

    let s = server("").await;
    let dir = tempfile::tempdir().unwrap();
    let original = Arc::new(Limiter::new(Some(1024)));
    let faster = Arc::new(Limiter::new(Some(16 << 20)));
    // Put the queue in debt so the first chunk would wait many minutes at the old rate.
    let debt = 1 << 20;
    let _ = tokio::time::timeout(Duration::ZERO, original.acquire(debt)).await;
    let dl = Download::start(
        Request {
            url: s.url("/gen/256K/changed.bin?seed=42").parse().unwrap(),
            headers: Default::default(),
            dest: Destination::Dir(dir.path().to_owned()),
        },
        Options {
            queue_limit: Some(original.clone()),
            ..fast_opts()
        },
    );
    tokio::time::timeout(Duration::from_secs(20), async {
        while original.taken() == debt {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the download waits at its original queue cap");

    dl.set_queue_limiter(Some(faster.clone()));
    let out = tokio::time::timeout(Duration::from_secs(20), dl.wait())
        .await
        .expect("the new queue cap takes effect immediately")
        .unwrap();
    assert_eq!(original.taken(), debt);
    assert_eq!(faster.taken(), out.size);
}

/// #39: under a low limit each connection waits seconds for its turn; Stop ends those waits
/// at once instead of waiting them out (it took about 4 s at 400 KB/s in the app).
#[tokio::test]
async fn stop_is_prompt_under_a_low_limit() {
    let s = server("").await;
    let dir = tempfile::tempdir().unwrap();
    let req = Request {
        url: s.url("/gen/8M/slow.bin?seed=41").parse().unwrap(),
        headers: Default::default(),
        dest: Destination::Dir(dir.path().to_owned()),
    };
    // The global cap starts unlimited: it only counts the bytes each connection pays for, until
    // the test needs a connection in a long wait.
    let global = std::sync::Arc::new(sdl_engine::limiter::Limiter::new(None));
    let opts = Options {
        speed_limit: Some(32 << 10),
        global: Some(global.clone()),
        ..fast_opts()
    };
    let dl = Download::start(req, opts);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while dl.snapshot().downloaded < 64 << 10 {
        assert!(std::time::Instant::now() < deadline, "never started");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    // A wait that can't pass for a slow machine (#201: a 1 s budget failed on a starved CPU,
    // where the stop itself took up to 3.4 s, about as long as the waits it must not sit out).
    // The cap goes to 32 KB/s with 4 MiB owed: any connection paying from now on waits two
    // minutes. Stop is pressed once one of them is in that wait.
    global.set(Some(32 << 10));
    let _ = tokio::time::timeout(std::time::Duration::ZERO, global.acquire(4 << 20)).await;
    let owed = global.taken();
    while global.taken() == owed {
        assert!(
            std::time::Instant::now() < deadline,
            "no connection paid again"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    // Measured from Stop: a stop that waited would take 2 minutes, a prompt one well under 10 s
    // however busy the machine (it still writes what arrived, and the resume state).
    dl.cancel();
    let stopped = tokio::time::timeout(std::time::Duration::from_secs(10), dl.wait())
        .await
        .expect("Stop waited out the speed limit");
    assert!(
        matches!(stopped, Err(sdl_engine::Error::Cancelled)),
        "{:?}",
        stopped.map(|o| o.size)
    );
}

#[tokio::test]
async fn the_finished_file_can_take_the_servers_date() {
    // Options → Downloads → "Set file creation date as provided by the server": the lab server
    // dates its files 1_790_000_000 s after the epoch.
    let s = server("").await;
    let dir = tempfile::tempdir().unwrap();
    let req = Request {
        url: s.url("/gen/1M/dated.bin?seed=40").parse().unwrap(),
        headers: Default::default(),
        dest: Destination::Dir(dir.path().to_owned()),
    };
    let opts = Options {
        server_time: true,
        ..fast_opts()
    };
    let out = Download::start(req, opts)
        .wait()
        .await
        .expect("download succeeds");
    let meta = std::fs::metadata(&out.path).unwrap();
    let server = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_790_000_000);
    assert_eq!(meta.modified().unwrap(), server);
    #[cfg(windows)]
    assert_eq!(meta.created().unwrap(), server);
    // Without the option the file keeps the time it was written.
    let dir = tempfile::tempdir().unwrap();
    let req = Request {
        url: s.url("/gen/1M/undated.bin?seed=41").parse().unwrap(),
        headers: Default::default(),
        dest: Destination::Dir(dir.path().to_owned()),
    };
    let out = Download::start(req, fast_opts()).wait().await.unwrap();
    assert_ne!(
        std::fs::metadata(&out.path).unwrap().modified().unwrap(),
        server
    );
}

#[tokio::test]
async fn a_pac_script_routes_through_its_proxy() {
    // The lab server stands in for the proxy: a proxy is sent the whole address and the lab
    // server answers by path, so a host that can't exist only works through the script's proxy.
    let s = server("").await;
    let port = s.url("/").parse::<url::Url>().unwrap().port().unwrap();
    let script = format!(
        "function FindProxyForURL(url, host) {{ \
           return dnsDomainIs(host, '.invalid') ? 'PROXY 127.0.0.1:{port}' : 'DIRECT'; }}"
    );
    let opts = Options {
        proxy: sdl_engine::Proxy::Pac {
            script: std::sync::Arc::from(script.as_str()),
        },
        max_connections: 1,
        ..fast_opts()
    };
    let dir = tempfile::tempdir().unwrap();
    let req = Request {
        url: "http://nowhere.invalid/gen/64K?seed=23".parse().unwrap(),
        headers: Default::default(),
        dest: Destination::Dir(dir.path().to_owned()),
    };
    let out = Download::start(req, opts)
        .wait()
        .await
        .expect("downloaded through the proxy");
    let mut want = vec![0; 64 << 10];
    content::fill(23, 0, &mut want);
    assert!(
        std::fs::read(&out.path).unwrap() == want,
        "content mismatch"
    );
}

/// #28: a one-time link (the second request for it is refused). The look Download File Info
/// makes is kept and the download reads it, with one connection or several (the others are
/// refused and connection 1 goes on alone); without it the download is refused, as reported.
#[tokio::test]
async fn a_one_time_link_is_read_from_the_kept_answer() {
    let s = server("").await;
    for (n, connections) in [(1u64, 1u32), (2, 8)] {
        let url: url::Url = s
            .url(&format!("/gen/2M/once{n}.zip?once=1&seed={n}"))
            .parse()
            .unwrap();
        let opts = Options {
            max_connections: connections,
            ..fast_opts()
        };
        let (info, kept) = sdl_engine::probe_kept(url.clone(), Default::default(), &opts)
            .await
            .unwrap();
        assert_eq!(info.size, Some(2 << 20));
        assert!(kept.is_some(), "a 200 from byte 0 is kept");
        let dir = tempfile::tempdir().unwrap();
        let req = Request {
            url: url.clone(),
            headers: Default::default(),
            dest: Destination::Dir(dir.path().to_owned()),
        };
        let out = Download::start_with(req, opts.clone(), kept)
            .wait()
            .await
            .unwrap_or_else(|e| panic!("{connections} connection(s): {e}"));
        let data = std::fs::read(&out.path).unwrap();
        let mut want = vec![0; data.len()];
        content::fill(n, 0, &mut want);
        assert!(data == want && data.len() == 2 << 20, "content");
    }
    // Asked again (the look's answer not kept): refused.
    let url: url::Url = s.url("/gen/1M/once9.zip?once=1&seed=9").parse().unwrap();
    sdl_engine::probe(url.clone(), Default::default(), &fast_opts())
        .await
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let req = Request {
        url,
        headers: Default::default(),
        dest: Destination::Dir(dir.path().to_owned()),
    };
    assert!(Download::start(req, fast_opts()).wait().await.is_err());
}

/// #361: a flush that holds up every write (as on NTFS) must not hold up the download: the
/// connections keep receiving meanwhile and none of them reconnects for it. Before: the
/// connections stood still during each 1.5 s flush, one per save tick, and were then told apart
/// as slow (reconnections, on top of the stalls).
#[tokio::test]
async fn a_slow_flush_does_not_stop_the_transfer() {
    let s = server("rate=2M").await;
    let dir = tempfile::tempdir().unwrap();
    let gate = std::sync::Arc::new(std::sync::RwLock::new(()));
    let opts = Options {
        save_interval: std::time::Duration::from_millis(100),
        slow_flush: Some(sdl_engine::download::SlowFlush {
            takes: std::time::Duration::from_millis(1500),
            gate: gate.clone(),
        }),
        ..fast_opts()
    };
    let download = Download::start(
        Request {
            url: s.url("/gen/64M/a.bin?seed=361").parse().unwrap(),
            headers: Default::default(),
            dest: Destination::Dir(dir.path().to_owned()),
        },
        opts,
    );
    let tick = std::time::Duration::from_millis(10);
    let deadline = std::time::Duration::from_secs(90);
    let progress_during_flush = tokio::time::timeout(deadline, async {
        while gate.try_read().is_ok() {
            assert!(!matches!(
                download.snapshot().state,
                sdl_engine::download::State::Done | sdl_engine::download::State::Failed
            ));
            tokio::time::sleep(tick).await;
        }
        let before = download.snapshot().downloaded;
        while gate.try_read().is_err() {
            let downloaded = download.snapshot().downloaded;
            if gate.try_read().is_err() && downloaded >= before + (1 << 20) {
                return true;
            }
            tokio::time::sleep(tick).await;
        }
        false
    })
    .await
    .expect("download starts an in-flight flush");
    assert!(
        progress_during_flush,
        "workers must receive data while the disk blocks writes"
    );
    let out = tokio::time::timeout(deadline, download.wait())
        .await
        .expect("download ends")
        .expect("download succeeds");
    assert_eq!(out.size, 64 << 20);
    let data = std::fs::read(&out.path).unwrap();
    let mut want = vec![0; data.len()];
    content::fill(361, 0, &mut want);
    assert!(data == want, "content mismatch");
    tokio::time::timeout(SETTLE, s.settled())
        .await
        .expect("every request ends");
    let log = s.log();
    // No connection reconnected because of the disk's stall: the probe, seven more, and the
    // planner's closing splits only.
    assert!(log.len() < 48, "{} requests: {log:?}", log.len());
}

/// #372: a server that refuses a browser's User-Agent with 403 (seen on a public
/// PDF) is asked once more with SDL's own, and the download goes on.
#[tokio::test]
async fn a_refused_browser_agent_is_asked_again_as_sdl() {
    let s = server("rate=20M&refuse_agent=Chrome").await;
    let browser = "Mozilla/5.0 (Windows NT 10.0) AppleWebKit/537.36 Chrome/156.0 Safari/537.36";
    let dir = tempfile::tempdir().unwrap();
    // Without the fallback, the 403 is the end of it.
    let refused = Download::start(
        Request {
            url: s.url("/gen/2M/a.bin?seed=372").parse().unwrap(),
            headers: Default::default(),
            dest: Destination::Dir(dir.path().to_owned()),
        },
        Options {
            user_agent: browser.to_owned(),
            ..fast_opts()
        },
    )
    .wait()
    .await;
    assert!(
        matches!(refused, Err(sdl_engine::Error::Status(s)) if s.as_u16() == 403),
        "{refused:?}"
    );
    // With it, the same download succeeds under SDL's agent, every connection.
    let out = Download::start(
        Request {
            url: s.url("/gen/2M/a.bin?seed=372").parse().unwrap(),
            headers: Default::default(),
            dest: Destination::Dir(dir.path().to_owned()),
        },
        Options {
            user_agent: browser.to_owned(),
            agent_fallback: Some("SDL-test".to_owned()),
            ..fast_opts()
        },
    )
    .wait()
    .await
    .expect("download succeeds after the fallback");
    assert_eq!(out.size, 2 << 20);
    tokio::time::timeout(SETTLE, s.settled())
        .await
        .expect("every request ends");
    let log = s.log();
    assert!(
        log.iter().any(|e| e.outcome.contains("refuse_agent")),
        "{log:?}"
    );
    assert!(
        log.iter()
            .filter(|e| e.status == 200 || e.status == 206)
            .all(|e| e.user_agent.as_deref() == Some("SDL-test")),
        "{log:?}"
    );
}

fn mirror_job(
    s: &LabServer,
    dest: &std::path::Path,
    mirrors: &[String],
) -> (Request, Options, Vec<u8>) {
    use sha2::{Digest, Sha256};
    let mut data = vec![0; 2 << 20];
    content::fill(17, 0, &mut data);
    let mut opts = fast_opts();
    opts.max_connections = 3;
    opts.checksum = Some(sdl_engine::verify::Hash {
        algo: sdl_engine::verify::Algo::Sha256,
        value: Sha256::digest(&data).to_vec(),
    });
    opts.mirrors = mirrors.iter().map(|m| m.parse().unwrap()).collect();
    let req = Request {
        url: s.url("/gen/2M/main.bin?seed=17").parse().unwrap(),
        dest: Destination::File(dest.to_owned()),
        headers: [
            (reqwest::header::COOKIE, "session=private".parse().unwrap()),
            (
                reqwest::header::AUTHORIZATION,
                "Bearer private".parse().unwrap(),
            ),
            (
                reqwest::header::REFERER,
                "https://private.test/".parse().unwrap(),
            ),
        ]
        .into_iter()
        .collect(),
    };
    (req, opts, data)
}

#[tokio::test]
async fn parallel_mirrors_transfer_overlapping_in_time_without_credentials() {
    let primary = server("rate=2M").await;
    let a = server("rate=1M").await;
    let b = server("rate=1M").await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("out.bin");
    let (req, opts, expected) = mirror_job(
        &primary,
        &dest,
        &[a.url("/gen/2M/a?seed=17"), b.url("/gen/2M/b?seed=17")],
    );
    Download::start(req, opts).wait().await.unwrap();
    assert_eq!(std::fs::read(dest).unwrap(), expected);
    let mut periods = vec![];
    for server in [&a, &b] {
        tokio::time::timeout(SETTLE, server.settled())
            .await
            .unwrap();
        let log = server.log();
        assert!(log.iter().all(|e| e.cookie.is_none()
            && e.authorization.is_none()
            && e.referer.is_none()
            && e.if_range.is_none()));
        let part = log
            .iter()
            .find(|e| e.status == 206 && e.bytes_sent > 16384)
            .unwrap();
        periods.push((part.t_start_ms, part.t_end_ms));
    }
    assert!(periods[0].0 < periods[1].1 && periods[1].0 < periods[0].1);
}

#[tokio::test]
async fn parallel_mirrors_reject_bad_samples_and_reassign_dropped_ranges() {
    let primary = server("rate=2M").await;
    let bad = server("").await;
    let flaky = server("drop_after=64K").await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("out.bin");
    let (req, opts, expected) = mirror_job(
        &primary,
        &dest,
        &[
            bad.url("/gen/2M/wrong?seed=19"),
            bad.url("/gen/2M/whole?seed=17&no_range=1"),
            bad.url("/gen/3M/wrong-size?seed=17"),
            flaky.url("/gen/2M/flaky?seed=17"),
        ],
    );
    Download::start(req, opts).wait().await.unwrap();
    assert_eq!(std::fs::read(dest).unwrap(), expected);
    bad.settled().await;
    assert_eq!(bad.log().len(), 5);
    assert!(flaky.log().iter().any(|e| e.outcome == "dropped"));
}

#[tokio::test]
async fn parallel_mirrors_recheck_after_cancellation_and_respect_opt_out() {
    let primary = server("rate=2M").await;
    let mirror = server("rate=1M").await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("out.bin");
    let (req, mut opts, expected) = mirror_job(&primary, &dest, &[mirror.url("/gen/2M/m?seed=17")]);
    let dl = Download::start(req.clone(), opts.clone());
    tokio::time::timeout(SETTLE, async {
        while dl.snapshot().downloaded < 256 * 1024 || mirror.log().len() < 3 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    dl.cancel();
    assert!(matches!(dl.wait().await, Err(sdl_engine::Error::Cancelled)));
    assert!(!dest.exists());
    mirror.settled().await;
    let before = mirror.log().len();
    let mut resume = opts.clone();
    resume.checksum = None;
    Download::resume(
        sdl_engine::state::state_path(&dest),
        req.headers.clone(),
        resume,
    )
    .unwrap()
    .wait()
    .await
    .unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), expected);
    mirror.settled().await;
    let after = mirror.log().len();
    assert!(after >= before + 3);
    opts.parallel_mirrors = false;
    let out = Download::start(
        Request {
            dest: Destination::File(dir.path().join("second.bin")),
            ..req
        },
        opts,
    )
    .wait()
    .await
    .unwrap();
    assert_eq!(std::fs::read(out.path).unwrap(), expected);
    assert_eq!(mirror.log().len(), after);
}

#[tokio::test]
async fn parallel_mirror_corruption_outside_samples_retries_primary_alone() {
    let primary = server("rate=2M").await;
    let dir = tempfile::tempdir().unwrap();
    let mirror = LabServer::start(Config {
        files: Some(dir.path().to_owned()),
        ..Config::default()
    })
    .await
    .unwrap();
    let dest = dir.path().join("out.bin");
    let (req, mut opts, expected) = mirror_job(&primary, &dest, &[mirror.url("/files/copy.bin")]);
    opts.max_connections = 2;
    let mut corrupt = expected.clone();
    corrupt[(1 << 20) + 16384..(2 << 20) - 16384].fill(0);
    std::fs::write(dir.path().join("copy.bin"), corrupt).unwrap();
    Download::start(req, opts).wait().await.unwrap();
    assert_eq!(std::fs::read(dest).unwrap(), expected);
    assert!(mirror.log().len() >= 4);
    assert_eq!(
        primary
            .log()
            .iter()
            .filter(|e| e.range.is_none() && e.cookie.is_some())
            .count(),
        2
    );
}

#[tokio::test]
async fn parallel_mirror_cancel_during_checks_preserves_state_and_existing_file() {
    let primary = server("rate=2M").await;
    let slow = server("range_latency_ms=10000").await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("out.bin");
    let existing = dir.path().join("other.bin");
    std::fs::write(&existing, b"existing user data").unwrap();
    let (req, opts, _) = mirror_job(&primary, &dest, &[slow.url("/gen/2M/slow?seed=17")]);
    let dl = Download::start(req, opts);
    tokio::time::timeout(SETTLE, async {
        while primary.log().iter().filter(|e| e.status == 206).count() < 3 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    dl.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(2), dl.wait())
        .await
        .unwrap();
    assert!(matches!(result, Err(sdl_engine::Error::Cancelled)));
    assert!(!dest.exists());
    assert!(sdl_engine::state::state_path(&dest).exists());
    assert!(sdl_engine::naming::part_path(&dest).exists());
    assert_eq!(std::fs::read(existing).unwrap(), b"existing user data");
}

async fn renewal_fixture(
    seed: u64,
    stall: bool,
) -> (
    LabServer,
    tempfile::TempDir,
    std::path::PathBuf,
    Options,
    tokio::task::JoinHandle<tokio::net::TcpStream>,
) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let s = server("rate=4M").await;
    let path = "/gen/8M/renew.bin?seed=14";
    let (dir, state) = paused(&s, path).await;
    let mut saved = sdl_engine::state::ResumeState::load(&state).unwrap();
    saved.url = format!("{}&expires=1", s.url(path)).parse().unwrap();
    saved.final_url = saved.url.clone();
    saved.write(&state).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut opts = fast_opts();
    opts.renewal_page = Some(
        format!("http://{}/original", listener.local_addr().unwrap())
            .parse()
            .unwrap(),
    );
    let body = format!(
        "<a href=\"{}\">file</a>",
        s.url(&format!("/gen/8M/renew.bin?seed={seed}"))
    );
    let task = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = [0; 8192];
        let n = socket.read(&mut buf).await.unwrap();
        let request = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
        assert!(request.starts_with("get /original "));
        assert!(!request.contains("authorization:") && !request.contains("cookie:"));
        let len = if stall { body.len() + 100 } else { body.len() };
        socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n{body}").as_bytes()).await.unwrap();
        socket
    });
    (s, dir, state, opts, task)
}

#[tokio::test]
async fn page_renewal_resumes_exact_file() {
    let (_s, _dir, state, opts, page) = renewal_fixture(14, false).await;
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(reqwest::header::COOKIE, "secret=value".parse().unwrap());
    let result = Download::resume(state.clone(), headers, opts)
        .unwrap()
        .wait()
        .await
        .unwrap();
    page.await.unwrap();
    let mut expected = vec![0; 8 << 20];
    content::fill(14, 0, &mut expected);
    assert!(std::fs::read(result.path).unwrap() == expected);
    assert!(!state.exists());
}

#[tokio::test]
async fn page_renewal_rejects_same_length_different_etag() {
    let (_s, _dir, state, opts, page) = renewal_fixture(15, false).await;
    let original = sdl_engine::state::ResumeState::load(&state).unwrap();
    let part = sdl_engine::naming::part_path(&original.dest);
    let before = std::fs::read(&part).unwrap();
    let result = Download::resume(state.clone(), Default::default(), opts)
        .unwrap()
        .wait()
        .await;
    assert!(matches!(result, Err(sdl_engine::Error::LinkExpired)));
    page.await.unwrap();
    assert!(std::fs::read(part).unwrap() == before);
    assert_eq!(
        sdl_engine::state::ResumeState::load(&state)
            .unwrap()
            .final_url,
        original.final_url
    );
}

#[tokio::test]
async fn page_renewal_cancel_during_page_read() {
    let (_s, _dir, state, opts, page) = renewal_fixture(14, true).await;
    let dl = Download::resume(state.clone(), Default::default(), opts).unwrap();
    let _socket = tokio::time::timeout(std::time::Duration::from_secs(6), page)
        .await
        .unwrap()
        .unwrap();
    dl.cancel();
    let result = dl.wait().await;
    assert!(matches!(result, Err(sdl_engine::Error::Cancelled)));
    assert!(state.exists());
}

#[tokio::test]
async fn page_renewal_mid_transfer_after_dropped_connection() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let s = server("rate=1M&drop_after=256K").await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut opts = fast_opts();
    opts.renewal_page = Some(
        format!("http://{}/original", listener.local_addr().unwrap())
            .parse()
            .unwrap(),
    );
    let body = format!(
        "<a href=\"{}\">file</a>",
        s.url("/gen/4M/active.bin?seed=23")
    );
    let page = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = [0; 8192];
        let mut n = 0;
        while !buf[..n].ends_with(b"\r\n\r\n") {
            let read = socket.read(&mut buf[n..]).await.unwrap();
            assert_ne!(read, 0);
            n += read;
        }
        assert!(buf.starts_with(b"GET /original "));
        socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
    });
    let (log, size) = fetch(&s, "/gen/4M/active.bin?seed=23&uses=4", 23, opts).await;
    assert_eq!(size, 4 << 20);
    assert!(log.iter().any(|e| e.outcome == "expired"));
    page.await.unwrap();
}

fn site_request() -> (reqwest::header::HeaderMap, Options) {
    let mut headers = Default::default();
    let mut opts = fast_opts();
    let rule = sdl_engine::siterules::SiteRule {
        headers: vec![("Referer".into(), "https://rules.test/".into())],
        user_agent: "RuleAgent/1".into(),
        connections: Some(2),
        proxy: Some(String::new()),
        ..Default::default()
    };
    rule.apply(&mut headers, &mut opts, 32);
    assert_eq!(opts.max_connections, 2);
    assert!(matches!(opts.proxy, sdl_engine::Proxy::None));
    (headers, opts)
}

#[tokio::test]
async fn site_rule_requests_and_redirects() {
    let s = server("").await;
    let dir = tempfile::tempdir().unwrap();
    let (headers, opts) = site_request();
    let url = s.url("/gen/4M/rules.bin?seed=7").parse().unwrap();
    let out = Download::start(
        Request {
            url,
            headers,
            dest: Destination::Dir(dir.path().into()),
        },
        opts,
    )
    .wait()
    .await
    .unwrap();
    let mut want = vec![0; 4 << 20];
    content::fill(7, 0, &mut want);
    assert!(std::fs::read(out.path).unwrap() == want);
    tokio::time::timeout(SETTLE, s.settled()).await.unwrap();
    assert!(!s.log().is_empty());
    assert!(
        s.log()
            .iter()
            .all(|e| e.user_agent.as_deref() == Some("RuleAgent/1")
                && e.referer.as_deref() == Some("https://rules.test/"))
    );
    s.clear_log();
    let target = format!("http://localhost:{}/gen/2M/cdn.bin?seed=3", s.addr().port());
    let (headers, opts) = site_request();
    let url = s.url(&redirect_path(&target)).parse().unwrap();
    Download::start(
        Request {
            url,
            headers,
            dest: Destination::Dir(dir.path().into()),
        },
        opts,
    )
    .wait()
    .await
    .unwrap();
    tokio::time::timeout(SETTLE, s.settled()).await.unwrap();
    assert!(!s.log().is_empty());
    assert!(
        s.log()
            .iter()
            .all(|e| e.user_agent.as_deref() != Some("RuleAgent/1")
                && e.referer.as_deref() != Some("https://rules.test/"))
    );
}

#[tokio::test]
async fn site_rule_stopped_edit_preserves_partial() {
    let s = server("rate=1M").await;
    let (_dir, state) = paused(&s, "/gen/8M/edit.bin?seed=7").await;
    let mut saved = sdl_engine::state::ResumeState::load(&state).unwrap();
    let original = saved.validators.clone();
    saved.validators = Default::default();
    saved.write(&state).unwrap();
    let before = std::fs::read(&state).unwrap();
    let (headers, opts) = site_request();
    assert!(matches!(
        Download::resume(state.clone(), headers, opts)
            .unwrap()
            .wait()
            .await,
        Err(sdl_engine::Error::BadState(_))
    ));
    assert_eq!(std::fs::read(&state).unwrap(), before);
    saved.validators = original;
    saved.write(&state).unwrap();
    s.clear_log();
    let (headers, opts) = site_request();
    let out = Download::resume(state, headers, opts)
        .unwrap()
        .wait()
        .await
        .unwrap();
    let mut want = vec![0; 8 << 20];
    content::fill(7, 0, &mut want);
    assert!(std::fs::read(out.path).unwrap() == want);
    assert!(
        s.log()
            .iter()
            .all(|e| e.user_agent.as_deref() == Some("RuleAgent/1"))
    );
}
