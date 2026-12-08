use std::collections::HashMap;
use std::fs::OpenOptions;
use std::sync::atomic::{AtomicU32, Ordering};

use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;

use super::*;

const IDLE_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Ed2kNetwork {
    pub is_server_connected: bool,
    pub is_high_id: bool,
    pub is_kad_firewalled: bool,
    pub kad_nodes: u32,
    pub is_behind_carrier_nat: bool,
    pub proxy_issue: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Ed2kStatus {
    #[default]
    Offline,
    Starting,
    Online {
        active: usize,
        kad_enabled: bool,
        network: Option<Ed2kNetwork>,
    },
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct Ed2kSession {
    commands: mpsc::UnboundedSender<Command>,
    status: watch::Receiver<Ed2kStatus>,
    next: Arc<AtomicU32>,
}

impl Ed2kSession {
    pub fn new(folder: PathBuf, rt: &tokio::runtime::Handle) -> Self {
        let (commands, receive) = mpsc::unbounded_channel();
        let (publish, status) = watch::channel(Ed2kStatus::Offline);
        rt.spawn(worker(folder, receive, publish));
        Self {
            commands,
            status,
            next: Arc::new(AtomicU32::new(1)),
        }
    }

    pub fn status(&self) -> Ed2kStatus {
        self.status.borrow().clone()
    }

    /// Drop network sockets and flush partial data, for example after an adapter change.
    pub fn disconnect(&self) {
        let _ = self.commands.send(Command::Disconnect);
    }

    /// Flush before the desktop drops its runtime.
    pub async fn shutdown(&self) {
        let (reply, done) = oneshot::channel();
        if self.commands.send(Command::Shutdown(reply)).is_ok() {
            let _ = timeout(START_TIMEOUT + STOP_TIMEOUT * 2, done).await;
        }
    }

    pub(super) fn start(
        &self,
        net: Network,
        hash: String,
        file: PathBuf,
        command: Value,
        limiter: Option<Arc<Limiter>>,
        cancel: CancellationToken,
    ) -> Result<SharedRun, Error> {
        let id = self
            .next
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .map_err(|_| Error::Ed2k("Kelpie run IDs exhausted".into()))?;
        let (progress, updates) = watch::channel(None);
        let (ended, result) = oneshot::channel();
        self.commands
            .send(Command::Start(Start {
                id,
                net,
                command,
                cancel,
                entry: Entry {
                    hash,
                    file,
                    limiter,
                    progress,
                    ended,
                    stopping: None,
                },
            }))
            .map_err(|_| session_ended())?;
        Ok(SharedRun {
            id,
            updates,
            result,
            commands: self.commands.clone(),
            done: false,
        })
    }

    pub(super) fn forget(&self, hash: String, file: PathBuf) {
        let _ = self.commands.send(Command::Forget(hash, file));
    }
}

pub(super) struct SharedRun {
    id: u32,
    updates: watch::Receiver<Option<Message>>,
    result: oneshot::Receiver<Result<Option<EngineError>, Error>>,
    commands: mpsc::UnboundedSender<Command>,
    done: bool,
}

impl SharedRun {
    pub(super) async fn read(&mut self) -> Result<Message, Error> {
        let result = tokio::select! {
            biased;
            Ok(()) = self.updates.changed() => {
                return Ok(self.updates.borrow_and_update().clone().expect("progress update"));
            }
            result = &mut self.result => result,
        };
        self.done = true;
        Ok(Message::Ended {
            run: self.id,
            error: result.map_err(|_| session_ended())??,
        })
    }

    pub(super) async fn close(mut self) -> Result<(), Error> {
        if self.done {
            return Ok(());
        }
        let _ = self.commands.send(Command::Stop(self.id));
        let result = (&mut self.result).await.map_err(|_| session_ended());
        self.done = true;
        result??.map_or(Ok(()), |error| Err(error.into()))
    }
}

impl Drop for SharedRun {
    fn drop(&mut self) {
        if !self.done {
            let _ = self.commands.send(Command::Stop(self.id));
        }
    }
}

fn session_ended() -> Error {
    Error::Ed2k("Kelpie session ended".into())
}

enum Command {
    Start(Start),
    Stop(u32),
    Forget(String, PathBuf),
    Disconnect,
    Shutdown(oneshot::Sender<()>),
}

struct Start {
    id: u32,
    net: Network,
    command: Value,
    cancel: CancellationToken,
    entry: Entry,
}

struct Entry {
    hash: String,
    file: PathBuf,
    limiter: Option<Arc<Limiter>>,
    progress: watch::Sender<Option<Message>>,
    ended: oneshot::Sender<Result<Option<EngineError>, Error>>,
    stopping: Option<Instant>,
}

struct Process {
    engine: Engine,
    _lock: File,
    net: Network,
    rate: u64,
    runs: HashMap<u32, Entry>,
    files: HashMap<String, PathBuf>,
    network: Option<Ed2kNetwork>,
    idle_since: Instant,
}

impl Process {
    async fn open(folder: &Path, net: Network, cancel: &CancellationToken) -> Result<Self, Error> {
        std::fs::create_dir_all(folder)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(folder.join("session.lock"))?;
        lock.try_lock().map_err(|error| {
            Error::Ed2k(format!("could not lock the shared Kelpie session: {error}"))
        })?;
        let files = saved_files(folder)?;
        let mut engine = Engine::spawn(&net.executable)?;
        let ready = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(Error::Cancelled),
            ready = engine.hello(&net, folder, 0) => ready,
        };
        if let Err(error) = ready {
            let _ = engine.close().await;
            return Err(error);
        }
        Ok(Self {
            engine,
            _lock: lock,
            net,
            rate: 0,
            runs: HashMap::new(),
            files,
            network: None,
            idle_since: Instant::now(),
        })
    }

    async fn add(&mut self, start: Start) -> Result<(), Error> {
        let Start {
            id,
            net,
            mut command,
            entry,
            cancel,
        } = start;
        if cancel.is_cancelled() {
            let _ = entry.ended.send(Err(Error::Cancelled));
            return Ok(());
        }
        if self.net != net {
            let _ = entry.ended.send(Err(Error::Ed2k(
                "Kelpie is using different network settings for another transfer".into(),
            )));
            return Ok(());
        }
        if self.runs.values().any(|run| run.hash == entry.hash)
            || self
                .files
                .get(&entry.hash)
                .is_some_and(|path| path != &entry.file && !partial_is_gone(path))
        {
            let _ = entry.ended.send(Err(Error::Ed2k(
                "another eD2k transfer already uses this file hash".into(),
            )));
            return Ok(());
        }
        command["run"] = json!(id);
        self.runs.insert(id, entry);
        self.update_rate().await?;
        self.engine.send(command).await
    }

    async fn update_rate(&mut self) -> Result<(), Error> {
        // Kelpie's cap is session-wide. The smallest requested cap is an upper
        // bound for every active download even if it monopolizes the session.
        let rate = self
            .runs
            .values()
            .filter_map(|run| run.limiter.as_ref().and_then(|limit| limit.get()))
            .min()
            .unwrap_or(0);
        if rate != self.rate {
            self.engine
                .send(json!({
                    "type": "update", "settings": self.net.settings,
                    "rateLimits": {"download": rate, "upload": self.net.upload}
                }))
                .await?;
            self.rate = rate;
        }
        Ok(())
    }

    async fn stop(&mut self, id: u32) -> Result<(), Error> {
        if let Some(entry) = self.runs.get_mut(&id)
            && entry.stopping.is_none()
        {
            self.engine.send(json!({"type": "stop", "run": id})).await?;
            entry.stopping = Some(Instant::now());
        }
        Ok(())
    }

    async fn forget(&mut self, hash: String, file: PathBuf) -> Result<(), Error> {
        if self.files.get(&hash) == Some(&file)
            && !self.runs.values().any(|entry| entry.hash == hash)
        {
            self.engine
                .send(json!({"type": "remove", "hash": hash}))
                .await?;
            self.files.remove(&hash);
        }
        Ok(())
    }

    async fn message(&mut self, message: Message) -> Result<(), Error> {
        match message {
            message @ Message::Progress { run, .. } => {
                if let Some(entry) = self.runs.get(&run) {
                    // Only partial downloads reserve a hash across stops. Seeding
                    // can leave a completed record, but never owns a partial file.
                    if entry.limiter.is_some() && self.files.get(&entry.hash) != Some(&entry.file) {
                        self.files.insert(entry.hash.clone(), entry.file.clone());
                    }
                    entry.progress.send_replace(Some(message));
                }
            }
            Message::Ended { run, error } => {
                if let Some(entry) = self.runs.remove(&run) {
                    let _ = entry.ended.send(Ok(error));
                    self.idle_since = Instant::now();
                    self.update_rate().await?;
                }
            }
            Message::Network { network } => self.network = Some(network),
            Message::Failed { error } => return Err(error.into()),
            _ => {}
        }
        Ok(())
    }

    fn status(&self) -> Ed2kStatus {
        Ed2kStatus::Online {
            active: self.runs.len(),
            kad_enabled: self.net.settings["enableKad"].as_bool().unwrap_or(false),
            network: self.network.clone(),
        }
    }

    async fn close(self, reason: Error) -> Result<(), Error> {
        let Process {
            engine,
            _lock,
            runs,
            ..
        } = self;
        let result = engine.close().await;
        for entry in runs.into_values() {
            let error = result.as_ref().err().unwrap_or(&reason);
            let _ = entry.ended.send(Err(error.clone()));
        }
        result
    }
}

fn partial_is_gone(path: &Path) -> bool {
    path.parent().is_some_and(Path::is_dir)
        && std::fs::metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
}

// Kelpie protocol 1 writes version 4 state. Read the partial paths to prevent
// another run with the same hash from replacing a paused transfer's block map.
pub(super) fn saved_files(folder: &Path) -> Result<HashMap<String, PathBuf>, Error> {
    #[derive(Deserialize)]
    struct State {
        transfers: Option<Vec<SavedFile>>,
    }
    #[derive(Deserialize)]
    struct SavedFile {
        hash: String,
        file: PathBuf,
    }
    let bytes = match std::fs::read(folder.join("state.json")) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(error) => return Err(error.into()),
    };
    let state: State = serde_json::from_slice(&bytes)
        .map_err(|error| Error::Ed2k(format!("invalid shared Kelpie state: {error}")))?;
    Ok(state
        .transfers
        .unwrap_or_default()
        .into_iter()
        .filter_map(|saved| {
            saved
                .file
                .file_name()?
                .to_str()?
                .ends_with(".sdl.part")
                .then_some((saved.hash.to_ascii_uppercase(), saved.file))
        })
        .collect())
}

async fn worker(
    folder: PathBuf,
    mut commands: mpsc::UnboundedReceiver<Command>,
    publish: watch::Sender<Ed2kStatus>,
) {
    enum Action {
        Command(Option<Command>),
        Message(Result<Message, Error>),
        Tick,
    }
    let mut process: Option<Process> = None;
    let mut ticks = interval(Duration::from_millis(250));
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let action = if let Some(running) = &mut process {
            tokio::select! {
                command = commands.recv() => Action::Command(command),
                message = running.engine.read() => Action::Message(message),
                _ = ticks.tick() => Action::Tick,
            }
        } else {
            Action::Command(commands.recv().await)
        };
        let result = match action {
            Action::Command(Some(Command::Start(start))) => {
                if start.cancel.is_cancelled() {
                    let _ = start.entry.ended.send(Err(Error::Cancelled));
                    continue;
                }
                if process
                    .as_ref()
                    .is_some_and(|p| p.runs.is_empty() && p.net != start.net)
                    && let Some(old) = process.take()
                {
                    let _ = old.close(Error::Cancelled).await;
                }
                if process.is_none() {
                    publish.send_replace(Ed2kStatus::Starting);
                    match Process::open(&folder, start.net.clone(), &start.cancel).await {
                        Ok(opened) => process = Some(opened),
                        Err(error) => {
                            publish.send_replace(if matches!(error, Error::Cancelled) {
                                Ed2kStatus::Offline
                            } else {
                                Ed2kStatus::Failed(error.to_string())
                            });
                            let _ = start.entry.ended.send(Err(error));
                            continue;
                        }
                    }
                }
                process.as_mut().unwrap().add(start).await
            }
            Action::Command(Some(Command::Stop(id))) => match &mut process {
                Some(p) => p.stop(id).await,
                None => Ok(()),
            },
            Action::Command(Some(Command::Forget(hash, file))) => match &mut process {
                Some(p) => p.forget(hash, file).await,
                None => Ok(()),
            },
            Action::Command(Some(Command::Disconnect)) => {
                disconnect(&mut process, &publish).await;
                continue;
            }
            Action::Command(Some(Command::Shutdown(reply))) => {
                disconnect(&mut process, &publish).await;
                let _ = reply.send(());
                break;
            }
            Action::Command(None) => {
                disconnect(&mut process, &publish).await;
                break;
            }
            Action::Message(message) => match message {
                Ok(message) => process.as_mut().unwrap().message(message).await,
                Err(error) => Err(error),
            },
            Action::Tick => {
                let p = process.as_mut().unwrap();
                if p.runs.is_empty() && p.idle_since.elapsed() >= IDLE_TIMEOUT {
                    disconnect(&mut process, &publish).await;
                    continue;
                }
                if p.runs.values().any(|entry| {
                    entry
                        .stopping
                        .is_some_and(|at| at.elapsed() >= STOP_TIMEOUT)
                }) {
                    Err(Error::Ed2k(
                        "Kelpie did not stop the transfer in time".into(),
                    ))
                } else {
                    p.update_rate().await
                }
            }
        };
        if let Err(error) = result {
            publish.send_replace(Ed2kStatus::Failed(error.to_string()));
            if let Some(failed) = process.take() {
                let _ = failed.close(error).await;
            }
        } else if let Some(running) = &process {
            let status = running.status();
            publish.send_if_modified(|current| {
                if *current == status {
                    return false;
                }
                *current = status;
                true
            });
        }
    }
}

async fn disconnect(process: &mut Option<Process>, publish: &watch::Sender<Ed2kStatus>) {
    let result = match process.take() {
        Some(old) => old.close(Error::Cancelled).await,
        None => Ok(()),
    };
    publish.send_replace(match result {
        Ok(()) => Ed2kStatus::Offline,
        Err(error) => Ed2kStatus::Failed(error.to_string()),
    });
}
