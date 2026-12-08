//! Kelpie protocol 1 over the child process's standard input and output.

use std::net::SocketAddr;
use std::process::Stdio;

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::time::{interval, timeout};

use super::*;

const START_TIMEOUT: Duration = Duration::from_secs(30);
const STOP_TIMEOUT: Duration = Duration::from_secs(15);

fn unescape_separators(body: &str) -> std::borrow::Cow<'_, str> {
    if body.starts_with("%7C") || body.starts_with("%7c") {
        body.replace("%7C", "|").replace("%7c", "|").into()
    } else {
        body.into()
    }
}

pub(super) fn parse_link_url(body: &str) -> Result<Url, url::ParseError> {
    let body = unescape_separators(body);
    let (base, extensions) = body
        .match_indices('|')
        .nth(4)
        .map_or((body.as_ref(), ""), |(at, _)| body.split_at(at));
    // Raw pipes are invalid in a URL authority. Keep optional fields in the path so
    // colons in hash sets and peer addresses are preserved as well.
    let base = base
        .replace("%7C", "%5F")
        .replace("%7c", "%5F")
        .replace('|', "%7C");
    let extensions = extensions.strip_prefix("|/").unwrap_or(extensions);
    Url::parse(&format!("ed2k://{base}%7C/{extensions}"))
}

pub(crate) struct FileLink {
    pub name: String,
    pub size: u64,
    hash: String,
    has_peer: bool,
}

impl FileLink {
    pub fn parse(url: &Url) -> Result<Self, Error> {
        fn invalid() -> Error {
            Error::Ed2k("invalid file link".into())
        }

        let body = url.as_str().strip_prefix("ed2k://").ok_or_else(invalid)?;
        let body = unescape_separators(body);
        let mut fields = body.split('|');
        if fields.next() != Some("")
            || !fields
                .next()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("file"))
        {
            return Err(invalid());
        }
        let name = fields
            .next()
            .filter(|name| !name.is_empty())
            .ok_or_else(invalid)?;
        let name = percent_encoding::percent_decode_str(name).decode_utf8_lossy();
        let name = naming::sanitize(name.rsplit(['/', '\\']).next().unwrap_or_default());
        let size = fields
            .next()
            .filter(|size| size.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|size| size.parse::<u64>().ok())
            .filter(|size| (1..=(256 << 30)).contains(size))
            .ok_or_else(invalid)?;
        let hash = fields
            .next()
            .filter(|hash| hash.len() == 32 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(invalid)?
            .to_ascii_uppercase();
        let has_peer = fields.any(|field| {
            let Some((kind, peers)) = field.split_once(',') else {
                return false;
            };
            kind.eq_ignore_ascii_case("sources")
                && peers.split(',').any(|peer| {
                    peer.trim()
                        .parse::<SocketAddr>()
                        .is_ok_and(|addr| addr.port() != 0)
                })
        });
        Ok(Self {
            name,
            size,
            hash,
            has_peer,
        })
    }
}

fn state_dir(dest: &Path) -> PathBuf {
    let mut name = dest.as_os_str().to_owned();
    name.push(".sdl.ed2k");
    name.into()
}

pub(crate) fn discard_state(dest: &Path) {
    let dir = state_dir(dest);
    if std::fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_dir()) {
        let _ = std::fs::remove_file(dir.join("state.json"));
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("state.json.") && name.ends_with(".tmp") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        let _ = std::fs::remove_dir(dir);
    }
}

fn absolute_env(key: &str) -> Result<Option<PathBuf>, Error> {
    std::env::var_os(key)
        .map(PathBuf::from)
        .map(|path| {
            if path.is_absolute() && path.is_file() {
                Ok(path)
            } else {
                Err(Error::Ed2k(format!(
                    "{key} must be the absolute path to an existing file"
                )))
            }
        })
        .transpose()
}

fn check_shared_limits(opts: &Options, shared: &Shared) -> Result<(), Error> {
    if opts.global.as_ref().and_then(|limit| limit.get()).is_some()
        || shared
            .queue_limit
            .borrow()
            .as_ref()
            .and_then(|limit| limit.get())
            .is_some()
    {
        return Err(Error::Ed2k(
            "shared speed limits are unsupported. Set a limit for this file instead".into(),
        ));
    }
    Ok(())
}

fn proxy_address(proxy: &Proxy) -> Result<String, Error> {
    if matches!(proxy, Proxy::None) {
        return Ok(String::new());
    }
    let invalid = || Error::Ed2k("use a direct connection or an explicit SOCKS5 proxy".into());
    let Proxy::Manual { url, login, .. } = proxy else {
        return Err(invalid());
    };
    let mut url = Url::parse(url).map_err(|_| invalid())?;
    if !matches!(url.scheme(), "socks5" | "socks5h") || url.host().is_none() || url.port().is_none()
    {
        return Err(invalid());
    }
    if let Some((user, password)) = login {
        url.set_username(user).map_err(|_| invalid())?;
        url.set_password(Some(password)).map_err(|_| invalid())?;
    }
    Ok(url.into())
}

pub(super) async fn transfer(
    url: Url,
    dest: Destination,
    saved: Option<ResumeState>,
    opts: Options,
    shared: Arc<Shared>,
    cancel: CancellationToken,
) -> Result<Outcome, Error> {
    let link = FileLink::parse(&url)?;
    if !opts.route.is_any() || !opts.dns.is_system() {
        return Err(Error::Ed2k(
            "system DNS and an unbound network adapter are required".into(),
        ));
    }
    let proxy = proxy_address(&opts.proxy)?;
    if opts.capture_guard.is_some() || opts.post.is_some() || opts.unlocker.is_some() {
        return Err(Error::Ed2k("this request requires a web download".into()));
    }
    check_shared_limits(&opts, &shared)?;
    let executable = absolute_env("SWOOPDL_KELPIE")?
        .ok_or_else(|| Error::Ed2k("set SWOOPDL_KELPIE to the Kelpie executable".into()))?;
    let server_list = absolute_env("SWOOPDL_ED2K_SERVER_LIST")?;
    if server_list.is_none() && !link.has_peer {
        return Err(Error::Ed2k(
            "set SWOOPDL_ED2K_SERVER_LIST to a server.met file or use a link with a peer address"
                .into(),
        ));
    }
    let dest = match dest {
        Destination::File(path) => path,
        Destination::Dir(dir) => naming::destination(&dir, &link.name),
    };
    let folder = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(folder).map_err(|_| Error::DestinationUnavailable(folder.into()))?;
    let state = state_path(&dest);
    let part = naming::part_path(&dest);
    let data_folder = state_dir(&dest);
    if !naming::path_fits(&dest)
        || !naming::path_fits(&data_folder.join("state.json.0000000000.tmp"))
    {
        return Err(Error::PathTooLong(dest));
    }
    let _reservation = naming::reserve(&dest).ok_or_else(|| Error::InUse(dest.clone()))?;
    let checksum = opts
        .checksum
        .as_ref()
        .or_else(|| saved.as_ref().and_then(|s| s.checksum.as_ref()));
    if let Some(saved) = &saved {
        if saved.ed2k_hash.as_deref() != Some(link.hash.as_str()) || saved.size != link.size {
            return Err(Error::BadState("eD2k file hash or size changed".into()));
        }
        if !std::fs::symlink_metadata(&data_folder).is_ok_and(|m| m.file_type().is_dir())
            || !std::fs::symlink_metadata(&part).is_ok_and(|m| m.file_type().is_file())
        {
            return Err(Error::BadState(
                "eD2k partial file or state directory is missing".into(),
            ));
        }
    } else {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        if state.exists() {
            return Err(Error::InUse(dest));
        }
        if let Some(volume) = disk::probe(folder.to_owned()).await {
            disk::check(&volume, link.size)?;
        }
        std::fs::create_dir(&data_folder)?;
        let mut saved = ResumeState::new(
            url.clone(),
            url.clone(),
            dest.clone(),
            link.size,
            Validators::default(),
        );
        saved.ed2k_hash = Some(link.hash.clone());
        saved.checksum = checksum.cloned();
        let file = match File::create_new(&part) {
            Ok(file) => file,
            Err(error) => {
                discard_state(&dest);
                return Err(error.into());
            }
        };
        drop(file);
        if let Err(error) = saved.write(&state) {
            let _ = std::fs::remove_file(&part);
            discard_state(&dest);
            return Err(error.into());
        }
        if let Some(hook) = &opts.on_file_created {
            (hook.0)(&part);
        }
    }

    downloading(&shared, &dest, Some(link.size), RANGES_YES);
    shared.limiter.set(opts.speed_limit);
    let mut engine = Engine::spawn(&executable)?;
    let settings = json!({
        "port": 0, "enableKad": false, "enableUpnp": false,
        "serverLists": server_list.into_iter().collect::<Vec<_>>(), "proxy": proxy,
    });
    let run = async {
        let start = async {
            engine.send(json!({
                "type": "hello", "protocol": 1, "dataFolder": std::path::absolute(&data_folder)?,
                "settings": settings, "rateLimits": {"download": shared.limiter.get().unwrap_or(0), "upload": 0},
            })).await?;
            match engine.read().await? {
                Message::Ready { protocol: 1 } => Ok(()),
                Message::Failed { error } => Err(error.into()),
                _ => Err(Error::Ed2k("Kelpie protocol 1 is required".into())),
            }
        };
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(Error::Cancelled),
            ready = timeout(START_TIMEOUT, start) => ready.map_err(|_| Error::Ed2k("Kelpie did not start in time".into()))??,
        }
        let mut rate = shared.limiter.get().unwrap_or(0);
        let command = json!({"type": "run", "run": 1, "mode": "download", "link": url, "file": std::path::absolute(&part)?});
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(Error::Cancelled),
            sent = engine.send(command) => sent?,
        }
        let mut updates = interval(Duration::from_secs(1));
        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(Error::Cancelled),
                _ = updates.tick() => {
                    check_shared_limits(&opts, &shared)?;
                    let new_rate = shared.limiter.get().unwrap_or(0);
                    if new_rate != rate {
                        engine.send(json!({"type": "update", "settings": settings, "rateLimits": {"download": new_rate, "upload": 0}})).await?;
                        rate = new_rate;
                    }
                }
                message = engine.read() => match message? {
                    Message::Progress { run: 1, received, download_rate, active_peers } => {
                        let received = received.min(link.size);
                        let mut view = shared.view.lock().unwrap();
                        view.downloaded = received;
                        view.connections = vec![ConnView {
                            id: 1, downloaded: received, speed: download_rate,
                            status: if active_peers > 0 { ConnStatus::Receiving } else { ConnStatus::Connecting },
                        }];
                    }
                    Message::Ended { run: 1, error } => return error.map_or(Ok(()), |error| Err(error.into())),
                    Message::Failed { error } => return Err(error.into()),
                    _ => {}
                },
            }
        }
    }.await;
    let stopped = engine.close().await;
    if matches!(run, Err(Error::Cancelled)) {
        return stopped.and(Err(Error::Cancelled));
    }
    run?;
    stopped?;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&part)?;
    if file.metadata()?.len() != link.size {
        return Err(Error::ShortBody);
    }
    verify_part(&shared, &dest, checksum).await?;
    shared.view.lock().unwrap().downloaded = link.size;
    let outcome = finish(&shared, Arc::new(file), &dest, link.size, None)?;
    discard_state(&dest);
    Ok(outcome)
}

#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Message {
    Ready {
        protocol: u32,
    },
    Progress {
        run: u32,
        #[serde(default)]
        received: u64,
        #[serde(default)]
        download_rate: u64,
        #[serde(default)]
        active_peers: u32,
    },
    Ended {
        run: u32,
        error: Option<EngineError>,
    },
    Failed {
        error: EngineError,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct EngineError {
    code: String,
    message: String,
}

impl From<EngineError> for Error {
    fn from(error: EngineError) -> Self {
        if error.code == "DISK_FULL" {
            Self::DiskFull
        } else {
            Self::Ed2k(error.message)
        }
    }
}

struct Engine {
    child: Child,
    input: ChildStdin,
    output: Lines<BufReader<ChildStdout>>,
}

impl Engine {
    fn spawn(executable: &Path) -> Result<Self, Error> {
        let mut command = Command::new(executable);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let mut child = command
            .spawn()
            .map_err(|error| Error::Ed2k(format!("could not start Kelpie: {error}")))?;
        let input = child.stdin.take().expect("piped Kelpie stdin");
        let output = BufReader::new(child.stdout.take().expect("piped Kelpie stdout")).lines();
        Ok(Self {
            child,
            input,
            output,
        })
    }

    async fn send(&mut self, value: Value) -> Result<(), Error> {
        let mut bytes = serde_json::to_vec(&value).map_err(io::Error::other)?;
        bytes.push(b'\n');
        timeout(START_TIMEOUT, self.input.write_all(&bytes))
            .await
            .map_err(|_| Error::Ed2k("Kelpie did not read a command in time".into()))??;
        Ok(())
    }

    async fn read(&mut self) -> Result<Message, Error> {
        let line = self
            .output
            .next_line()
            .await?
            .ok_or_else(|| Error::Ed2k("Kelpie closed its output".into()))?;
        serde_json::from_str(&line)
            .map_err(|error| Error::Ed2k(format!("invalid Kelpie response: {error}")))
    }

    async fn close(self) -> Result<(), Error> {
        let Self {
            mut child,
            input,
            mut output,
        } = self;
        drop(input); // EOF ends the run and flushes Kelpie's durable state.
        let drain = async {
            while output.next_line().await?.is_some() {}
            Ok(())
        };
        match timeout(STOP_TIMEOUT, async {
            tokio::try_join!(child.wait(), drain)
        })
        .await
        {
            Ok(Ok((status, ()))) if status.success() => Ok(()),
            Ok(Ok((status, ()))) => Err(Error::Ed2k(format!("Kelpie exited with {status}"))),
            Ok(Err(error)) => Err(error.into()),
            Err(_) => {
                let _ = child.kill().await;
                Err(Error::Ed2k("Kelpie did not stop in time".into()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;
    use tokio::net::{TcpListener, TcpStream};

    const HASH: &str = "a448017aaf21d8525fc10ae87aa6729d";

    #[tokio::test]
    async fn reads_file_metadata_without_starting_kelpie() {
        let url = parse_url(&format!(
            "ed2k://|file|..%2Ftest%20%E2%98%83.txt|3|{HASH}|/"
        ))
        .unwrap();
        let info = probe(url.clone(), HeaderMap::new(), &Options::default())
            .await
            .unwrap();
        assert_eq!(info.file_name, "test ☃.txt");
        assert_eq!(info.size, Some(3));
        assert_eq!(info.final_url, url);
    }

    #[test]
    fn handles_escaped_delimiters_and_hash_sets() {
        let url = parse_url(&format!("ed2k://%7Cfile%7Ctest.txt%7C3%7C{HASH}%7C/")).unwrap();
        assert_eq!(
            FileLink::parse(&url).unwrap().hash,
            HASH.to_ascii_uppercase()
        );

        let url = parse_url(&format!(
            "ed2k://|file|test.txt|3|{HASH}|p={HASH}:{HASH}|/|sources,127.0.0.1:4662|/"
        ))
        .unwrap();
        assert!(FileLink::parse(&url).unwrap().has_peer);
        assert!(url.as_str().contains(&format!("p={HASH}:{HASH}")));
    }

    #[test]
    fn rejects_non_file_links_and_invalid_sizes_or_hashes() {
        for body in [
            "|server|example.net|/".to_owned(),
            format!("|file|test.txt|0|{HASH}|/"),
            "|file|test.txt|3|wrong|/".to_owned(),
        ] {
            let url = parse_url(&format!("ed2k://{body}")).unwrap();
            assert!(matches!(FileLink::parse(&url), Err(Error::Ed2k(_))));
        }
    }

    #[tokio::test]
    #[ignore = "requires SWOOPDL_KELPIE set to a local Kelpie executable"]
    async fn pauses_resumes_and_finishes_from_a_loopback_peer() {
        assert!(std::env::var_os("SWOOPDL_ED2K_SERVER_LIST").is_none());
        let dir = tempfile::tempdir().unwrap();
        let seed = dir.path().join("seed.txt");
        std::fs::write(&seed, b"abc").unwrap();
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = socket.local_addr().unwrap();
        drop(socket);

        let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_url = format!("socks5://{}", proxy.local_addr().unwrap());
        // Kelpie filters local addresses as peer sources. The test proxy routes only the
        // documentation address in this link to the loopback seeder.
        let proxy_task = tokio::spawn(async move {
            while let Ok((stream, _)) = proxy.accept().await {
                tokio::spawn(relay_to_seeder(stream, address));
            }
        });
        let url = parse_url(&format!(
            "ed2k://|file|test.txt|3|{HASH}|/|sources,192.0.2.1:{}|/",
            address.port()
        ))
        .unwrap();
        let opts = Options {
            proxy: Proxy::Manual {
                url: proxy_url,
                login: None,
                http: true,
                https: true,
            },
            ..Options::default()
        };
        let dest = dir.path().join("test.txt");
        let state = state_path(&dest);
        let dl = Download::start(
            Request {
                url: url.clone(),
                headers: HeaderMap::new(),
                dest: Destination::File(dest.clone()),
            },
            opts.clone(),
        );
        timeout(Duration::from_secs(10), async {
            loop {
                let snapshot = dl.snapshot();
                assert!(snapshot.failure.is_none(), "{:?}", snapshot.failure);
                if !snapshot.connections.is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .unwrap();
        dl.cancel();
        assert!(matches!(dl.wait().await, Err(Error::Cancelled)));
        assert!(state.is_file());
        assert!(state_dir(&dest).join("state.json").is_file());
        assert!(!dest.exists());

        let mut seeder = Engine::spawn(&absolute_env("SWOOPDL_KELPIE").unwrap().unwrap()).unwrap();
        seeder
            .send(json!({
                "type": "hello", "protocol": 1, "dataFolder": dir.path().join("seeder"),
                "settings": {"port": address.port()},
            }))
            .await
            .unwrap();
        let ready = timeout(START_TIMEOUT, seeder.read())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(ready, Message::Ready { protocol: 1 }));
        seeder
            .send(json!({"type": "run", "run": 1, "mode": "seed", "link": url, "file": seed}))
            .await
            .unwrap();
        timeout(Duration::from_secs(10), async {
            loop {
                match seeder.read().await.unwrap() {
                    Message::Progress { received: 3, .. } => break,
                    Message::Ended {
                        error: Some(error), ..
                    } => panic!("{}", error.message),
                    _ => {}
                }
            }
        })
        .await
        .unwrap();
        let dl = Download::resume(state.clone(), HeaderMap::new(), opts).unwrap();
        let result = timeout(Duration::from_secs(45), dl.wait())
            .await
            .unwrap()
            .unwrap();
        seeder.close().await.unwrap();
        proxy_task.abort();
        assert_eq!(result.size, 3);
        assert_eq!(std::fs::read(&result.path).unwrap(), b"abc");
        assert!(!state.exists());
        assert!(!state_dir(&dest).exists());
        assert!(!naming::part_path(&dest).exists());
    }

    async fn relay_to_seeder(mut stream: TcpStream, address: SocketAddr) -> io::Result<()> {
        let mut greeting = [0; 3];
        stream.read_exact(&mut greeting).await?;
        assert_eq!(greeting, [5, 1, 0]);
        stream.write_all(&[5, 0]).await?;
        let mut request = [0; 10];
        stream.read_exact(&mut request).await?;
        if request[..8] != [5, 1, 0, 1, 192, 0, 2, 1]
            || request[8..] != address.port().to_be_bytes()
        {
            stream.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
            return Ok(());
        }
        let mut seed = match TcpStream::connect(address).await {
            Ok(seed) => seed,
            Err(_) => {
                stream.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
                return Ok(());
            }
        };
        stream.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0]).await?;
        tokio::io::copy_bidirectional(&mut stream, &mut seed).await?;
        Ok(())
    }
}
