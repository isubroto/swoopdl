//! Folder polling adapted from upstream crates/app/src/torrentwatch.rs at 1783656.
//! GPL-3.0-or-later. Only an acknowledged offer advances the persistent record.
use std::collections::{BTreeMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::{mpsc, oneshot};

const EVERY: Duration = Duration::from_secs(5);
const FILE: &str = "watched.json";
type Seen = (u64, SystemTime);
type Listing = BTreeMap<String, Seen>;

#[derive(Default)]
struct Record {
    loaded: bool,
    seen: Listing,
    previous: Listing,
    dirty: bool,
    retry: BTreeMap<String, (Seen, Instant)>,
}

fn is_torrent(name: &str) -> bool {
    name.len() > ".torrent".len() && name.to_ascii_lowercase().ends_with(".torrent")
}

fn stamp(path: &Path) -> io::Result<Option<Seen>> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > sdl_torrent::MAX_TORRENT_FILE {
        return Ok(None);
    }
    Ok(Some((meta.len(), meta.modified()?)))
}

impl Record {
    fn scan(&mut self, dir: &Path, file: &Path) -> io::Result<Vec<(String, Seen)>> {
        if !dir.is_absolute() {
            return Err(io::Error::other("Choose an absolute folder path"));
        }
        if !self.loaded {
            match std::fs::File::open(file) {
                Ok(input) => {
                    let (saved, seen): (PathBuf, Listing) =
                        serde_json::from_reader(io::BufReader::new(input))?;
                    if saved == dir {
                        self.seen = seen;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            self.loaded = true;
        }
        let mut listing = Listing::new();
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if is_torrent(&name) {
                match stamp(&entry.path()) {
                    Ok(Some(version)) => {
                        listing.insert(name, version);
                    }
                    Ok(None) => {}
                    Err(e) => {
                        tracing::warn!("watched torrent metadata: {e}");
                        if let Some(old) = self.seen.get(&name) {
                            listing.insert(name, *old);
                        }
                    }
                }
            }
        }
        let before = self.seen.len();
        self.seen.retain(|name, _| listing.contains_key(name));
        self.dirty |= before != self.seen.len();
        self.save(dir, file)?;
        self.retry
            .retain(|name, (v, until)| listing.get(name) == Some(v) && *until > Instant::now());
        let new = listing
            .iter()
            .filter(|(name, version)| {
                self.previous.get(*name) == Some(*version)
                    && self.seen.get(*name) != Some(*version)
                    && !self.retry.contains_key(*name)
            })
            .map(|(n, v)| (n.clone(), *v))
            .collect();
        self.previous = listing;
        Ok(new)
    }

    fn save(&mut self, dir: &Path, file: &Path) -> io::Result<()> {
        if self.dirty {
            let parent = file
                .parent()
                .ok_or_else(|| io::Error::other("Missing state folder"))?;
            std::fs::create_dir_all(parent)?;
            let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
            serde_json::to_writer(&mut tmp, &(dir, &self.seen))?;
            tmp.as_file().sync_all()?;
            tmp.persist(file)?;
            self.dirty = false;
        }
        Ok(())
    }
}

fn read(path: &Path, version: Seen) -> io::Result<Option<Vec<u8>>> {
    if stamp(path)? != Some(version) {
        return Ok(None);
    }
    let bytes = sdl_torrent::read_file(path)?;
    Ok((stamp(path)? == Some(version) && bytes.len() as u64 == version.0).then_some(bytes))
}

/// Refuse automatic writes through links or into occupied or unreadable paths.
pub fn free(meta: &sdl_torrent::Meta, dir: &Path) -> bool {
    let base = meta.folder_in(dir);
    meta.files.iter().all(|f| {
        let target = base.join(&f.path);
        target
            .ancestors()
            .take_while(|p| *p != dir)
            .all(|p| match p.symlink_metadata() {
                Ok(m) => p != target && m.is_dir(),
                Err(e) => e.kind() == io::ErrorKind::NotFound,
            })
    })
}

pub struct Event {
    pub path: PathBuf,
    pub result: Result<sdl_torrent::Meta, String>,
    pub ack: oneshot::Sender<bool>,
}

#[derive(Default)]
pub struct Watch {
    dir: PathBuf,
    quiet: bool,
    record: Arc<Mutex<Record>>,
    last: Option<Instant>,
    task: Option<tokio::task::JoinHandle<()>>,
    events: Option<mpsc::Receiver<Event>>,
    reported: HashSet<PathBuf>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

impl Watch {
    pub fn configure(&mut self, dir: &str, quiet: bool) {
        if self.dir != Path::new(dir) || self.quiet != quiet {
            *self = Self::default();
            self.dir = dir.into();
            self.quiet = quiet;
        }
    }

    pub fn report(&mut self, path: &Path, failed: bool) -> bool {
        if failed {
            self.reported.insert(path.to_owned())
        } else {
            self.reported.remove(path);
            false
        }
    }

    pub fn due(&self) -> bool {
        self.task.as_ref().is_none_or(|t| t.is_finished())
            && self.last.is_none_or(|t| t.elapsed() >= EVERY)
    }

    pub fn next(&mut self) -> Option<Event> {
        self.events.as_mut()?.try_recv().ok()
    }

    pub fn start(
        &mut self,
        rt: &tokio::runtime::Handle,
        host: crate::torrents::Host,
        known: HashSet<String>,
    ) {
        self.last = Some(Instant::now());
        let (tx, rx) = mpsc::channel(1);
        self.events = Some(rx);
        let dir = self.dir.clone();
        let record = self.record.clone();
        self.task = Some(rt.spawn(async move {
            if let Err(e) = run(&dir, record, host, known, &tx).await {
                let (ack, wait) = oneshot::channel();
                let _ = tx
                    .send(Event {
                        path: dir,
                        result: Err(e.to_string()),
                        ack,
                    })
                    .await;
                let _ = wait.await;
                tokio::time::sleep(Duration::from_secs(60)).await;
            }
        }));
    }
}

async fn run(
    dir: &Path,
    record: Arc<Mutex<Record>>,
    host: crate::torrents::Host,
    known: HashSet<String>,
    tx: &mpsc::Sender<Event>,
) -> io::Result<()> {
    let file = crate::torrents::state_dir()
        .ok_or_else(|| io::Error::other("Missing torrent state folder"))?
        .join(FILE);
    scan_batch(dir, file, record, host, known, tx).await
}

async fn scan_batch(
    dir: &Path,
    file: PathBuf,
    record: Arc<Mutex<Record>>,
    host: crate::torrents::Host,
    mut known: HashSet<String>,
    tx: &mpsc::Sender<Event>,
) -> io::Result<()> {
    let (r, d, f) = (record.clone(), dir.to_owned(), file.clone());
    let listing = tokio::task::spawn_blocking(move || r.lock().unwrap().scan(&d, &f)).await??;
    for (name, version) in listing {
        let path = dir.join(&name);
        let p = path.clone();
        let bytes = tokio::task::spawn_blocking(move || read(&p, version)).await?;
        let result = match bytes {
            Ok(None) => continue,
            Err(e) => Err(e.to_string()),
            Ok(Some(bytes)) => {
                async {
                    let session = host.session(known.clone()).await?;
                    session
                        .metadata(
                            &sdl_torrent::Source::File(bytes),
                            Duration::from_secs(60),
                            None,
                        )
                        .await
                        .map_err(|e| crate::errors::torrent(&e))
                }
                .await
            }
        };
        let hash = result.as_ref().ok().map(|m| m.info_hash.clone());
        let (ack, wait) = oneshot::channel();
        if tx.send(Event { path, result, ack }).await.is_err() {
            break;
        }
        let Ok(handled) = wait.await else { break };
        if handled {
            known.extend(hash);
            let (r, d, f) = (record.clone(), dir.to_owned(), file.clone());
            tokio::task::spawn_blocking(move || {
                let mut record = r.lock().unwrap();
                record.seen.insert(name, version);
                record.dirty = true;
                record.save(&d, &f)
            })
            .await??;
        } else {
            record
                .lock()
                .unwrap()
                .retry
                .insert(name, (version, Instant::now() + Duration::from_secs(60)));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn stable_files_retry_until_ack_and_survive_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let state = dir.join("state").join(FILE);
        let path = dir.join("item.TORRENT");
        let mut r = Record::default();
        fs::create_dir(dir.join("folder.torrent")).unwrap();
        fs::write(dir.join("other.txt"), "ignored").unwrap();
        fs::File::create(dir.join("large.torrent"))
            .unwrap()
            .set_len(sdl_torrent::MAX_TORRENT_FILE + 1)
            .unwrap();
        fs::write(&path, []).unwrap();
        assert!(r.scan(dir, &state).unwrap().is_empty());
        fs::write(&path, b"partial").unwrap();
        assert!(r.scan(dir, &state).unwrap().is_empty());
        let first = r.scan(dir, &state).unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(r.scan(dir, &state).unwrap(), first);
        fs::write(&path, b"changed during read").unwrap();
        assert!(read(&path, first[0].1).unwrap().is_none());
        assert!(r.scan(dir, &state).unwrap().is_empty());
        let ready = r.scan(dir, &state).unwrap();
        assert_eq!(ready.len(), 1);
        r.seen.extend(ready);
        r.dirty = true;
        r.save(dir, &state).unwrap();
        let mut restored = Record::default();
        for _ in 0..2 {
            assert!(restored.scan(dir, &state).unwrap().is_empty());
        }
        fs::rename(&path, dir.join("away")).unwrap();
        assert!(restored.scan(dir, &state).unwrap().is_empty());
        fs::rename(dir.join("away"), &path).unwrap();
        let mut restarted = Record::default();
        assert!(restarted.scan(dir, &state).unwrap().is_empty());
        assert_eq!(restarted.scan(dir, &state).unwrap().len(), 1);
    }

    #[test]
    fn missing_folder_and_failed_state_write_recover() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("incoming");
        let file = tmp.path().join(FILE);
        let mut r = Record::default();
        assert!(r.scan(&dir, &file).is_err());
        fs::create_dir(&dir).unwrap();
        assert!(r.scan(&dir, &file).unwrap().is_empty());
        fs::create_dir(&file).unwrap();
        r.dirty = true;
        assert!(r.save(&dir, &file).is_err());
        assert!(r.dirty);
        fs::remove_dir(&file).unwrap();
        r.save(&dir, &file).unwrap();
        assert!(!r.dirty);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn file_metadata_and_occupied_destination() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let session = sdl_torrent::Torrents::start(sdl_torrent::Config {
            dht: false,
            offline: true,
            ..sdl_torrent::Config::new(dir.join("session"))
        })
        .await
        .unwrap();
        let path = dir.join("one.torrent");
        fs::write(&path, b"broken").unwrap();
        let lookup = |source| session.metadata(source, Duration::from_secs(5), None);
        let bad = sdl_torrent::Source::File(
            read(&path, stamp(&path).unwrap().unwrap())
                .unwrap()
                .unwrap(),
        );
        assert!(lookup(&bad).await.is_err());
        let data=b"d4:infod6:lengthi5e4:name5:a.bin12:piece lengthi16384e6:pieces20:01234567890123456789ee";
        fs::write(&path, data).unwrap();
        let src = sdl_torrent::Source::File(
            read(&path, stamp(&path).unwrap().unwrap())
                .unwrap()
                .unwrap(),
        );
        let meta = lookup(&src).await.unwrap();
        assert!(free(&meta, dir));
        fs::write(dir.join("a.bin"), b"keep").unwrap();
        assert!(!free(&meta, dir));
        assert_eq!(fs::read(dir.join("a.bin")).unwrap(), b"keep");
        assert_eq!(fs::read(path).unwrap(), data);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn worker_delivers_in_order_and_retries_interrupted_offer() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let file = dir.join(FILE);
        let host = crate::torrents::Host::new();
        host.set_config(Some(sdl_torrent::Config {
            offline: true,
            dht: false,
            ..sdl_torrent::Config::new(dir.join("session"))
        }));
        let bytes = b"d4:infod6:lengthi5e4:name5:a.bin12:piece lengthi16384e6:pieces20:01234567890123456789ee";
        for name in ["b.torrent", "a.torrent"] {
            fs::write(dir.join(name), bytes).unwrap();
        }
        let (tx, mut rx) = mpsc::channel(1);
        let record = Arc::new(Mutex::new(Record::default()));
        let batch = || {
            scan_batch(
                dir,
                file.clone(),
                record.clone(),
                host.clone(),
                HashSet::new(),
                &tx,
            )
        };
        batch().await.unwrap();
        let receive = async {
            let a = rx.recv().await.unwrap();
            assert_eq!(a.path, dir.join("a.torrent"));
            let hash = a.result.unwrap().info_hash;
            a.ack.send(true).unwrap();
            let b = rx.recv().await.unwrap();
            assert_eq!(b.path, dir.join("b.torrent"));
            assert_eq!(b.result.unwrap().info_hash, hash);
            drop(b.ack);
        };
        tokio::time::timeout(Duration::from_secs(15), async {
            let (result, ()) = tokio::join!(batch(), receive);
            result.unwrap();
        })
        .await
        .unwrap();
        let mut restarted = Record::default();
        restarted.scan(dir, &file).unwrap();
        let pending = restarted.scan(dir, &file).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].0, "b.torrent");
    }

    #[tokio::test]
    async fn disabling_drops_pending_offer_and_cancels_worker() {
        let mut watch = Watch::default();
        watch.configure("incoming", true);
        let (tx, rx) = mpsc::channel(1);
        watch.events = Some(rx);
        let (ack, wait) = oneshot::channel();
        tx.send(Event {
            path: "queued.torrent".into(),
            result: Err("invalid".into()),
            ack,
        })
        .await
        .unwrap();
        let (guard, done) = oneshot::channel::<()>();
        watch.task = Some(tokio::spawn(async move {
            std::future::pending::<()>().await;
            drop(guard);
        }));
        watch.configure("", false);
        assert!(watch.next().is_none());
        assert!(wait.await.is_err());
        assert!(done.await.is_err());
    }
}

#[test]
fn torrentwatch_reports_once_until_recovery() {
    let mut watch = Watch::default();
    let path = Path::new("broken.torrent");
    assert!(watch.report(path, true));
    assert!(!watch.report(path, true));
    assert!(!watch.report(path, false));
    assert!(watch.report(path, true));
}
