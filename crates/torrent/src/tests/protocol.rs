use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[test]
fn web_seed_boundaries() {
    let allowed =
        |s, proxy, offline| web_seed_allowed(&url::Url::parse(s).unwrap(), proxy, offline);
    for url in [
        "file:///tmp/x",
        "udp://example.org:80",
        "http://localhost.",
        "http://192.168.1.1",
        "http://169.254.169.254",
        "http://[::1]",
        "https://user:password@example.org/",
        "http://[::ffff:127.0.0.1]",
    ] {
        assert!(!allowed(url, false, false), "{url}");
        assert!(!allowed(url, true, false), "{url}");
    }
    assert!(allowed("https://example.org/", true, false));
    assert!(!allowed("https://example.org/", false, true));
    assert!(allowed("http://127.0.0.1/", false, true));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn required_encryption_rejects_plain_then_transfers() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let src = root.join("set");
    std::fs::create_dir(&src).unwrap();
    let data: Vec<_> = (0..131075).map(|i| (i % 251) as u8).collect();
    std::fs::write(src.join("payload"), &data).unwrap();
    let torrent = make_torrent(&src).await;
    let seed = Torrents::start(offline(&root.join("seed"))).await.unwrap();
    seed.set_encryption(Encryption::Require);
    let h = seed.add(&torrent, &src, None, vec![], false).await.unwrap();
    wait_for(&seed, &h, "seed ready", 10, |s| s.phase == Phase::Finished).await;
    let addr = seed.listen_addr().unwrap();
    let mut plain = tokio::net::TcpStream::connect(addr).await.unwrap();
    let mut handshake = b"\x13BitTorrent protocol".to_vec();
    handshake.extend([0; 8]);
    handshake.extend_from_slice(
        librqbit::torrent_from_bytes(&torrent)
            .unwrap()
            .info_hash
            .0
            .as_slice(),
    );
    handshake.extend([1; 20]);
    plain.write_all(&handshake).await.unwrap();
    plain.shutdown().await.unwrap();
    let mut reply = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), plain.read_to_end(&mut reply))
        .await
        .unwrap();
    assert!(!reply.starts_with(b"\x13BitTorrent protocol"));
    let mut cfg = offline(&root.join("client"));
    cfg.encryption = Encryption::Require;
    let client = Torrents::start(cfg).await.unwrap();
    let out = root.join("out");
    client
        .add(&torrent, &out, None, vec![addr], false)
        .await
        .unwrap();
    wait_for(&client, &h, "encrypted transfer", 20, |s| {
        s.phase == Phase::Finished
    })
    .await;
    assert_eq!(std::fs::read(out.join("payload")).unwrap(), data);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn web_seed_retries_pauses_and_verifies_ranges() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let src = root.join("set");
    std::fs::create_dir(&src).unwrap();
    let data: Vec<_> = (0..65539).map(|i| (i % 251) as u8).collect();
    std::fs::write(src.join("a b.bin"), &data).unwrap();
    let mut torrent = make_torrent(&src).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let url = format!("{origin}/");
    assert_eq!(torrent.pop(), Some(b'e'));
    torrent.extend(format!("8:url-list{}:{url}e", url.len()).bytes());
    let out = root.join("out");
    let mut cfg = offline(&root.join("client"));
    cfg.web_seeds = false;
    let disabled = Torrents::start(cfg).await.unwrap();
    let h = disabled
        .add(&torrent, &root.join("disabled"), None, vec![], false)
        .await
        .unwrap();
    wait_for(&disabled, &h, "running", 10, |s| {
        s.phase == Phase::Downloading
    })
    .await;
    assert!(disabled.web_seeds(&h).is_empty());
    let client = Torrents::start(offline(&root.join("on"))).await.unwrap();
    client
        .add(&torrent, &out, None, vec![], false)
        .await
        .unwrap();
    let (signal, ready) = tokio::sync::oneshot::channel();
    let payload = data.clone();
    let server = tokio::spawn(async move {
        let mut signal = Some(signal);
        for attempt in 0.. {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut req = vec![];
            while !req.ends_with(b"\r\n\r\n") {
                req.push(socket.read_u8().await.unwrap());
            }
            let req = String::from_utf8(req).unwrap().to_ascii_lowercase();
            assert!(req.starts_with("get /set/a%20b.bin "), "{req}");
            if attempt == 0 {
                socket
                    .write_all(b"HTTP/1.1 503 Busy\r\nContent-Length: 0\r\n\r\n")
                    .await
                    .unwrap();
                continue;
            }
            if attempt == 1 {
                signal.take().unwrap().send(()).unwrap();
                let _ = socket.read_u8().await;
                continue;
            }
            let (start, end) = req
                .lines()
                .find_map(|l| l.strip_prefix("range: bytes="))
                .unwrap()
                .split_once('-')
                .unwrap();
            let (start, end) = (
                start.parse::<usize>().unwrap(),
                end.parse::<usize>().unwrap(),
            );
            let bytes = &payload[start..=end];
            let header = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                payload.len(),
                bytes.len()
            );
            socket.write_all(header.as_bytes()).await.unwrap();
            socket.write_all(bytes).await.unwrap();
        }
    });
    tokio::time::timeout(Duration::from_secs(15), ready)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(client.web_seeds(&h)[0].origin, origin);
    client.pause(&h).await.unwrap();
    assert!(client.web_seeds(&h).is_empty());
    client.resume(&h).await.unwrap();
    wait_for(&client, &h, "web seed", 20, |s| s.phase == Phase::Finished).await;
    assert_eq!(std::fs::read(out.join("a b.bin")).unwrap(), data);
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn corrupt_web_seed_is_dropped_without_completing_the_piece() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let src = root.join("set");
    std::fs::create_dir(&src).unwrap();
    std::fs::write(src.join("payload"), b"right").unwrap();
    let mut torrent = make_torrent(&src).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    assert_eq!(torrent.pop(), Some(b'e'));
    torrent.extend(format!("8:url-listl{}:{url}ee", url.len()).bytes());
    let client = Torrents::start(offline(&root.join("client")))
        .await
        .unwrap();
    let h = client
        .add(&torrent, &root.join("out"), None, vec![], false)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = vec![];
        while !request.ends_with(b"\r\n\r\n") {
            request.push(socket.read_u8().await.unwrap());
        }
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nwrong")
            .await
            .unwrap();
        socket.shutdown().await.unwrap();
        while !client.web_seeds(&h).iter().any(|s| s.failed) {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(client.pieces(&h), vec![false]);
    assert_ne!(client.stats(&h).unwrap().phase, Phase::Finished);
    assert_eq!(client.web_seeds(&h)[0].fetched, 0);
}
