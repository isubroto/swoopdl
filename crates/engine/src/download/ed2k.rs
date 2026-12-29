//! Kelpie protocol 1 over the child process's standard input and output.

use std::net::SocketAddr;
use std::process::Stdio;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::time::{interval, timeout};

use super::*;

mod session;
pub use session::{Ed2kNetwork, Ed2kSession, Ed2kStatus};

const START_TIMEOUT: Duration = Duration::from_secs(30);
const STOP_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ed2kOptions {
    pub executable: Option<PathBuf>,
    pub server_list: Option<PathBuf>,
    pub node_list: Option<PathBuf>,
    pub enable_kad: bool,
    pub enable_upnp: bool,
    /// Refresh managed bootstrap lists when the desktop app starts.
    pub refresh_lists: bool,
    /// TCP and UDP listen port. Zero lets Kelpie select a free port.
    pub port: u16,
    /// Upload cap per transfer in KiB/s. Zero means unlimited.
    pub upload_kib: u32,
    /// Continue sharing after a download finishes.
    pub seed_after_download: bool,
    /// Automatic sharing limits. Zero leaves that limit off.
    pub seed_ratio_percent: u16,
    pub seed_minutes: u32,
}

impl Ed2kOptions {
    pub fn validate_paths(&self) -> Result<(), Error> {
        absolute_file(self.executable.as_deref(), "Kelpie executable")?;
        absolute_file(self.server_list.as_deref(), "server.met")?;
        if self.enable_kad {
            absolute_file(self.node_list.as_deref(), "nodes.dat")?;
        }
        Ok(())
    }
}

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

fn absolute_file(path: Option<&Path>, key: &str) -> Result<Option<PathBuf>, Error> {
    path.map(|path| {
        if path.is_absolute() && path.is_file() {
            Ok(path.to_owned())
        } else {
            Err(Error::Ed2k(format!(
                "{key} must be the absolute path to an existing file"
            )))
        }
    })
    .transpose()
}

fn absolute_env(key: &str) -> Result<Option<PathBuf>, Error> {
    absolute_file(std::env::var_os(key).as_deref().map(Path::new), key)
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

#[derive(Clone, PartialEq, Eq)]
struct Network {
    executable: PathBuf,
    settings: Value,
    upload: u64,
}

fn network(opts: &Options, link: &FileLink) -> Result<Network, Error> {
    if !opts.route.is_any() || !opts.dns.is_system() {
        return Err(Error::Ed2k(
            "system DNS and an unbound network adapter are required".into(),
        ));
    }
    let proxy = proxy_address(&opts.proxy)?;
    if opts.capture_guard.is_some() || opts.post.is_some() || opts.unlocker.is_some() {
        return Err(Error::Ed2k("this request requires a web download".into()));
    }
    let ed2k = &opts.ed2k;
    ed2k.validate_paths()?;
    let executable = match &ed2k.executable {
        Some(path) => path.clone(),
        None => absolute_env("SWOOPDL_KELPIE")?.ok_or_else(|| {
            Error::Ed2k("install Kelpie or set SWOOPDL_KELPIE to its executable".into())
        })?,
    };
    let server_list = match &ed2k.server_list {
        Some(path) => Some(path.clone()),
        None => absolute_env("SWOOPDL_ED2K_SERVER_LIST")?,
    };
    let node_list = ed2k.node_list.as_ref().filter(|_| ed2k.enable_kad);
    if server_list.is_none() && node_list.is_none() && !link.has_peer {
        return Err(Error::Ed2k(
            "choose a server.met file, enable Kad with nodes.dat, or use a link with a peer address"
                .into(),
        ));
    }
    if ed2k.enable_upnp && !proxy.is_empty() {
        return Err(Error::Ed2k(
            "turn off eD2k port mapping when using a SOCKS5 proxy".into(),
        ));
    }
    let settings = json!({
        "port": ed2k.port, "enableKad": ed2k.enable_kad, "enableUpnp": ed2k.enable_upnp,
        "serverLists": server_list.into_iter().collect::<Vec<_>>(),
        "nodeLists": node_list.into_iter().collect::<Vec<_>>(), "proxy": proxy,
    });
    Ok(Network {
        executable,
        settings,
        upload: u64::from(ed2k.upload_kib) * 1024,
    })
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
    let mut net = network(&opts, &link)?;
    let use_session = saved
        .as_ref()
        .map_or(opts.ed2k_session.is_some(), |state| state.shared_ed2k);
    let session = if use_session {
        Some(opts.ed2k_session.as_ref().ok_or_else(|| {
            Error::Ed2k("this transfer needs its original shared Kelpie session folder".into())
        })?)
    } else {
        if opts.ed2k_session.is_some() {
            // A legacy partial has its own Kelpie state and uses a separate listener.
            net.settings["port"] = json!(0);
        }
        None
    };
    check_shared_limits(&opts, &shared)?;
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
    let space;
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
        space = disk::resume(&part, link.size).await?;
    } else {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        if state.exists() {
            return Err(Error::InUse(dest));
        }
        space = disk::promise(folder.to_owned(), link.size).await?;
        std::fs::create_dir(&data_folder)?;
        let mut saved = ResumeState::new(
            url.clone(),
            url.clone(),
            dest.clone(),
            link.size,
            Validators::default(),
        );
        saved.ed2k_hash = Some(link.hash.clone());
        saved.shared_ed2k = use_session;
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

    if let Some(space) = &space {
        space.part(&part);
    }
    downloading(&shared, &dest, Some(link.size), RANGES_YES);
    shared.limiter.set(opts.speed_limit);
    let part_absolute = std::path::absolute(&part)?;
    let command =
        json!({"type": "run", "run": 1, "mode": "download", "link": url, "file": part_absolute});
    let mut rate = shared.limiter.get().unwrap_or(0);
    let mut engine = if let Some(session) = session {
        Run::Shared(session.start(
            net.clone(),
            link.hash.clone(),
            part_absolute.clone(),
            command,
            Some(shared.limiter.clone()),
            cancel.clone(),
        )?)
    } else {
        Run::local(&net, &data_folder, rate, command, &cancel).await?
    };
    let run = async {
        let mut updates = interval(Duration::from_secs(1));
        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(Error::Cancelled),
                _ = updates.tick() => {
                    check_shared_limits(&opts, &shared)?;
                    let new_rate = shared.limiter.get().unwrap_or(0);
                    if new_rate != rate && let Run::Local(engine) = &mut engine {
                        engine.send(json!({"type": "update", "settings": net.settings, "rateLimits": {"download": new_rate, "upload": net.upload}})).await?;
                        rate = new_rate;
                    }
                }
                message = engine.read() => match message? {
                    Message::Progress { received, download_rate, active_peers, .. } => {
                        let received = received.min(link.size);
                        let mut view = shared.view.lock().unwrap();
                        view.downloaded = received;
                        view.connections = vec![ConnView {
                            id: 1, downloaded: received, speed: download_rate,
                            status: if active_peers > 0 { ConnStatus::Receiving } else { ConnStatus::Connecting },
                        }];
                    }
                    Message::Ended { error, .. } => return error.map_or(Ok(()), |error| Err(error.into())),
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
    let outcome = finish(&shared, Arc::new(file), &dest, link.size, None, false)?;
    if let Some(session) = session {
        session.forget(link.hash, part_absolute);
    }
    discard_state(&dest);
    Ok(outcome)
}

pub(super) async fn seed(
    url: Url,
    file: PathBuf,
    opts: Options,
    automatic: bool,
    shared: Arc<Shared>,
    cancel: CancellationToken,
) -> Result<Outcome, Error> {
    let link = FileLink::parse(&url)?;
    let net = network(&opts, &link)?;
    let metadata = std::fs::metadata(&file)?;
    if !metadata.is_file() || metadata.len() != link.size {
        return Err(Error::Ed2k(
            "the file size does not match the eD2k link".into(),
        ));
    }
    let _reservation = naming::reserve(&file).ok_or_else(|| Error::InUse(file.clone()))?;
    let file_absolute = std::path::absolute(&file)?;
    let command =
        json!({"type": "run", "run": 1, "mode": "seed", "link": url, "file": file_absolute});
    let state;
    let mut engine = if let Some(session) = &opts.ed2k_session {
        Run::Shared(session.start(
            net,
            link.hash.clone(),
            file_absolute,
            command,
            None,
            cancel.clone(),
        )?)
    } else {
        state = tempfile::tempdir()?;
        Run::local(&net, state.path(), 0, command, &cancel).await?
    };
    let run = async {
        let minutes = if automatic { opts.ed2k.seed_minutes } else { 0 };
        let ratio = if automatic { opts.ed2k.seed_ratio_percent } else { 0 };
        let timer = tokio::time::sleep(Duration::from_secs(u64::from(minutes) * 60));
        tokio::pin!(timer);
        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(Error::Cancelled),
                _ = &mut timer, if minutes > 0 => return Ok(()),
                message = engine.read() => match message? {
                    Message::Progress { received, uploaded, .. } => {
                        if received == link.size {
                            downloading(&shared, &file, Some(link.size), RANGES_NO);
                            shared.view.lock().unwrap().downloaded = link.size;
                        }
                        if ratio > 0 && u128::from(uploaded) * 100 >= u128::from(link.size) * u128::from(ratio) {
                            return Ok(());
                        }
                    }
                    Message::Ended { error, .. } => return error.map_or(Ok(()), |error| Err(error.into())),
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
    Ok(Outcome {
        path: file,
        size: link.size,
    })
}

#[derive(Clone, Deserialize)]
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
        #[serde(default)]
        uploaded: u64,
    },
    Ended {
        run: u32,
        error: Option<EngineError>,
    },
    Failed {
        error: EngineError,
    },
    Network {
        #[serde(flatten)]
        network: Ed2kNetwork,
    },
    #[serde(other)]
    Other,
}

#[derive(Clone, Deserialize)]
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

enum Run {
    Local(Box<Engine>),
    Shared(session::SharedRun),
}

impl Run {
    async fn local(
        net: &Network,
        folder: &Path,
        download: u64,
        command: Value,
        cancel: &CancellationToken,
    ) -> Result<Self, Error> {
        let mut engine = Engine::spawn(&net.executable)?;
        let start = async {
            engine.hello(net, folder, download).await?;
            engine.send(command).await
        };
        let result = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(Error::Cancelled),
            ready = start => ready,
        };
        if let Err(error) = result {
            let stopped = engine.close().await;
            return if matches!(error, Error::Cancelled) {
                stopped.and(Err(error))
            } else {
                Err(error)
            };
        }
        Ok(Self::Local(Box::new(engine)))
    }

    async fn read(&mut self) -> Result<Message, Error> {
        match self {
            Self::Local(engine) => engine.read().await,
            Self::Shared(run) => run.read().await,
        }
    }

    async fn close(self) -> Result<(), Error> {
        match self {
            Self::Local(engine) => engine.close().await,
            Self::Shared(run) => run.close().await,
        }
    }
}

struct Engine {
    child: Child,
    input: ChildStdin,
    output: Lines<BufReader<ChildStdout>>,
}

impl Engine {
    async fn hello(&mut self, net: &Network, folder: &Path, download: u64) -> Result<(), Error> {
        let start = async {
            self.send(json!({
                "type": "hello", "protocol": 1, "dataFolder": std::path::absolute(folder)?,
                "settings": net.settings, "rateLimits": {"download": download, "upload": net.upload},
            })).await?;
            match self.read().await? {
                Message::Ready { protocol: 1 } => Ok(()),
                Message::Failed { error } => Err(error.into()),
                _ => Err(Error::Ed2k("Kelpie protocol 1 is required".into())),
            }
        };
        timeout(START_TIMEOUT, start)
            .await
            .map_err(|_| Error::Ed2k("Kelpie did not start in time".into()))?
    }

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

    #[test]
    fn reads_kelpie_network_status_fields() {
        let message: Message = serde_json::from_value(json!({
            "type": "network", "isServerConnected": true, "isHighId": true,
            "kadNodes": 17, "isKadFirewalled": true, "isBehindCarrierNat": true,
            "proxyIssue": "noUdp",
        }))
        .unwrap();
        let Message::Network { network } = message else {
            panic!("expected network status")
        };
        assert_eq!(
            network,
            Ed2kNetwork {
                is_server_connected: true,
                is_high_id: true,
                kad_nodes: 17,
                is_kad_firewalled: true,
                is_behind_carrier_nat: true,
                proxy_issue: "noUdp".into(),
            }
        );
    }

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
        let address = test_listen_address();

        let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_url = format!("socks5://{}", proxy.local_addr().unwrap());
        // Kelpie filters local addresses as peer sources. The test proxy routes only the
        // documentation address in this link to the loopback seeder.
        let proxy_task = tokio::spawn(async move {
            while let Ok((stream, _)) = proxy.accept().await {
                tokio::spawn(relay_to_seeders(stream, [address]));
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

        let seeder = Download::seed_ed2k(
            url,
            seed,
            Options {
                ed2k: Ed2kOptions {
                    port: address.port(),
                    upload_kib: 64,
                    seed_ratio_percent: 100,
                    ..Ed2kOptions::default()
                },
                ..Options::default()
            },
            true,
        );
        timeout(Duration::from_secs(10), async {
            loop {
                let snapshot = seeder.snapshot();
                assert!(snapshot.failure.is_none(), "{:?}", snapshot.failure);
                if snapshot.downloaded == 3 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .unwrap();
        let dl = Download::resume(state.clone(), HeaderMap::new(), opts).unwrap();
        let result = timeout(Duration::from_secs(45), dl.wait())
            .await
            .unwrap()
            .unwrap();
        let shared = timeout(Duration::from_secs(10), seeder.wait())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(shared.size, 3);
        proxy_task.abort();
        assert_eq!(result.size, 3);
        assert_eq!(std::fs::read(&result.path).unwrap(), b"abc");
        assert!(!state.exists());
        assert!(!state_dir(&dest).exists());
        assert!(!naming::part_path(&dest).exists());
    }

    async fn relay_to_seeders<const N: usize>(
        mut stream: TcpStream,
        addresses: [SocketAddr; N],
    ) -> io::Result<()> {
        let mut greeting = [0; 3];
        stream.read_exact(&mut greeting).await?;
        assert_eq!(greeting, [5, 1, 0]);
        stream.write_all(&[5, 0]).await?;
        let mut request = [0; 10];
        stream.read_exact(&mut request).await?;
        let address = addresses
            .into_iter()
            .enumerate()
            .find_map(|(index, address)| {
                (request[..8] == [5, 1, 0, 1, 192, 0, 2, (index + 1) as u8]
                    && request[8..] == address.port().to_be_bytes())
                .then_some(address)
            });
        let Some(address) = address else {
            stream.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
            return Ok(());
        };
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

    #[tokio::test]
    #[ignore = "requires SWOOPDL_KELPIE set to a local Kelpie executable"]
    async fn shares_one_listener_and_resumes_both_links_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("client");
        let rt = tokio::runtime::Handle::current();
        let session = Ed2kSession::new(folder.clone(), &rt);
        let client_address = test_listen_address();
        let seed_addresses = [test_listen_address(), test_listen_address()];
        let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_url = format!("socks5://{}", proxy.local_addr().unwrap());
        let proxy_task = tokio::spawn(async move {
            while let Ok((stream, _)) = proxy.accept().await {
                tokio::spawn(relay_to_seeders(stream, seed_addresses));
            }
        });
        let mut opts = Options {
            ed2k_session: Some(session.clone()),
            ed2k: Ed2kOptions {
                port: client_address.port(),
                ..Default::default()
            },
            proxy: Proxy::Manual {
                url: proxy_url,
                login: None,
                http: true,
                https: true,
            },
            ..Default::default()
        };
        let payloads: [(&str, &[u8], &str); 2] = [
            ("first.txt", b"abc", HASH),
            ("second.txt", b"a", "bde52cb31de33e46245e05fbdbd6fb24"),
        ];
        let files: Vec<_> = payloads
            .into_iter()
            .enumerate()
            .map(|(index, (name, bytes, hash))| {
                let url = parse_url(&format!(
                    "ed2k://|file|{name}|{}|{hash}|/|sources,192.0.2.{}:{}|/",
                    bytes.len(),
                    index + 1,
                    seed_addresses[index].port()
                ))
                .unwrap();
                let dest = dir.path().join(name);
                let seed = dir.path().join(format!("seed-{name}"));
                std::fs::write(&seed, bytes).unwrap();
                (url, dest, seed, bytes)
            })
            .collect();
        let start = |(url, dest, _, _): &(Url, PathBuf, PathBuf, &[u8])| {
            Download::start(
                Request {
                    url: url.clone(),
                    headers: HeaderMap::new(),
                    dest: Destination::File(dest.clone()),
                },
                opts.clone(),
            )
        };
        let first = start(&files[0]);
        let second = start(&files[1]);
        wait_for_session(&session, 2).await;
        drop(
            timeout(Duration::from_secs(2), TcpStream::connect(client_address))
                .await
                .unwrap()
                .unwrap(),
        );
        let competing = Ed2kSession::new(folder.clone(), &rt);
        let attempt = Download::start(
            Request {
                url: files[0].0.clone(),
                headers: HeaderMap::new(),
                dest: Destination::File(dir.path().join("competing.txt")),
            },
            Options {
                ed2k_session: Some(competing.clone()),
                ..opts.clone()
            },
        );
        let error = attempt.wait().await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("could not lock the shared Kelpie session")
        );
        competing.shutdown().await;
        first.cancel();
        assert!(matches!(first.wait().await, Err(Error::Cancelled)));
        wait_for_session(&session, 1).await;
        assert!(second.snapshot().failure.is_none());
        second.cancel();
        assert!(matches!(second.wait().await, Err(Error::Cancelled)));
        session.shutdown().await;
        assert_eq!(session.status(), Ed2kStatus::Offline);
        assert_eq!(session::saved_files(&folder).unwrap().len(), 2);

        let seeds: Vec<_> = files
            .iter()
            .enumerate()
            .map(|(index, (url, _, seed, bytes))| {
                let session = Ed2kSession::new(dir.path().join(format!("seeder-{index}")), &rt);
                let options = Options {
                    ed2k_session: Some(session.clone()),
                    ed2k: Ed2kOptions {
                        port: seed_addresses[index].port(),
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let run = Download::seed_ed2k(url.clone(), seed.clone(), options, false);
                (run, session, bytes.len() as u64)
            })
            .collect();
        for (seed, _, size) in &seeds {
            timeout(Duration::from_secs(10), async {
                loop {
                    let snapshot = seed.snapshot();
                    assert!(snapshot.failure.is_none(), "{snapshot:?}");
                    if snapshot.downloaded == *size {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(30)).await;
                }
            })
            .await
            .unwrap();
        }
        let resumed = Ed2kSession::new(folder, &rt);
        opts.ed2k_session = Some(resumed.clone());
        let resume = |dest: &Path| {
            let state = state_path(dest);
            assert!(ResumeState::load(&state).unwrap().uses_shared_ed2k());
            Download::resume(state, HeaderMap::new(), opts.clone()).unwrap()
        };
        let first = resume(&files[0].1);
        let second = resume(&files[1].1);
        let finished = timeout(Duration::from_secs(20), async {
            loop {
                let a = first.snapshot();
                let b = second.snapshot();
                assert!(a.failure.is_none() && b.failure.is_none(), "{a:?} {b:?}");
                if a.state == State::Done && b.state == State::Done {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await;
        assert!(
            finished.is_ok(),
            "{:?} {:?}",
            first.snapshot(),
            second.snapshot()
        );
        let (first, second) = timeout(Duration::from_secs(45), async {
            tokio::join!(first.wait(), second.wait())
        })
        .await
        .unwrap();
        first.unwrap();
        second.unwrap();
        for (_, dest, _, bytes) in files {
            assert_eq!(std::fs::read(dest).unwrap(), bytes);
        }
        for (seed, session, _) in seeds {
            seed.cancel();
            assert!(matches!(seed.wait().await, Err(Error::Cancelled)));
            session.shutdown().await;
        }
        resumed.shutdown().await;
        proxy_task.abort();
    }

    async fn wait_for_session(session: &Ed2kSession, expected: usize) {
        timeout(Duration::from_secs(10), async {
            loop {
                match session.status() {
                    Ed2kStatus::Online {
                        active,
                        network: Some(_),
                        ..
                    } if active == expected => return,
                    Ed2kStatus::Failed(error) => panic!("{error}"),
                    _ => tokio::time::sleep(Duration::from_millis(30)).await,
                }
            }
        })
        .await
        .unwrap();
    }

    fn test_listen_address() -> SocketAddr {
        loop {
            // Windows can reserve UDP ranges that remain valid for TCP.
            let udp = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            let address = udp.local_addr().unwrap();
            if std::net::TcpListener::bind(address).is_ok() {
                return address;
            }
        }
    }
}
