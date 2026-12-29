//! Only files exclusively created for this torrent qualify for automatic deletion.
use crate::torrents::{ShareEnd, TorrentSpec};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::SystemTime;
use std::{fs, io};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CreatedFile {
    pub(crate) index: usize,
    pub(crate) path: PathBuf,
    created: SystemTime,
    pub(crate) size: u64,
    #[cfg(unix)]
    inode: (u64, u64),
}

fn safe_path(root: &Path, path: &Path) -> bool {
    if !root.is_absolute()
        || path == root
        || !path.starts_with(root)
        || path.components().any(|c| matches!(c, Component::ParentDir))
    {
        return false;
    }
    path.ancestors().all(|p| match fs::symlink_metadata(p) {
        Ok(m) => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                m.file_attributes() & 0x400 == 0
            }
            #[cfg(not(windows))]
            {
                !m.is_symlink()
            }
        }
        Err(e) => e.kind() == io::ErrorKind::NotFound,
    })
}

#[cfg(unix)]
fn inode(m: &fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (m.dev(), m.ino())
}

/// Run on the download worker immediately before adding to the engine. An existing
/// file (including a resumed partial) never acquires ownership from its name.
pub fn reserve(
    spec: &TorrentSpec,
    entries: &[sdl_torrent::FileEntry],
    stop: &Mutex<bool>,
) -> Vec<CreatedFile> {
    let mut made = Vec::new();
    let chosen = spec.files.as_ref().map(|files| {
        files
            .iter()
            .copied()
            .collect::<std::collections::HashSet<_>>()
    });
    for (index, entry) in entries.iter().enumerate() {
        if *stop.lock().unwrap() {
            break;
        }
        if entry.padding
            || chosen.as_ref().is_some_and(|files| !files.contains(&index))
            || !entry
                .path
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
        {
            continue;
        }
        let path = spec.folder.join(&entry.path);
        if !safe_path(&spec.folder, &path) {
            continue;
        }
        if let Some(parent) = path.parent()
            && fs::create_dir_all(parent).is_ok()
            && let Ok(file) = fs::File::create_new(&path)
            && let Ok(meta) = file.metadata()
            && let Ok(created) = meta.created()
        {
            made.push(CreatedFile {
                index,
                path,
                created,
                size: entry.size,
                #[cfg(unix)]
                inode: inode(&meta),
            });
        }
    }
    made
}

fn delete_owned(spec: &TorrentSpec, verify: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    let mut targets = Vec::new();
    for file in &spec.owned {
        if spec
            .files
            .as_ref()
            .is_some_and(|files| !files.contains(&file.index))
        {
            continue;
        }
        if !safe_path(&spec.folder, &file.path) {
            return Err(io::Error::other("Unsafe torrent file path. Files kept."));
        }
        let meta = match fs::symlink_metadata(&file.path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            other => other?,
        };
        #[cfg(unix)]
        if inode(&meta) != file.inode {
            continue;
        }
        if meta.is_file() && meta.created()? == file.created && meta.len() == file.size {
            targets.push((file, meta.modified()?));
        }
    }
    if targets.is_empty() {
        return Ok(());
    }
    verify()?;
    for (file, modified) in targets {
        let meta = fs::symlink_metadata(&file.path)?;
        if !safe_path(&spec.folder, &file.path)
            || !meta.is_file()
            || meta.len() != file.size
            || meta.modified()? != modified
            || meta.created()? != file.created
        {
            return Err(io::Error::other("Torrent file changed during verification"));
        }
        #[cfg(unix)]
        if inode(&meta) != file.inode {
            return Err(io::Error::other("Torrent file replaced"));
        }
        fs::remove_file(&file.path)?;
    }
    Ok(())
}

pub struct Ending {
    pub id: u64,
    pub end: ShareEnd,
    cancel: Arc<AtomicBool>,
    result: mpsc::Receiver<Result<(), String>>,
}

impl Drop for Ending {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Ending {
    pub fn start(
        rt: &tokio::runtime::Handle,
        id: u64,
        session: Option<Arc<sdl_torrent::Torrents>>,
        spec: TorrentSpec,
        end: ShareEnd,
        metadata: Option<PathBuf>,
    ) -> Self {
        let (tx, result) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let interrupted = cancel.clone();
        rt.spawn(async move {
            let outcome = async {
                if let Some(t) = session
                    && t.has(&spec.hash)
                {
                    t.remove(&spec.hash, false)
                        .await
                        .map_err(|e| e.to_string())?;
                }
                if end == ShareEnd::RemoveWithFiles {
                    tokio::task::spawn_blocking(move || {
                        delete_owned(&spec, || {
                            let path = metadata
                                .ok_or_else(|| io::Error::other("Missing torrent metadata"))?;
                            let bytes = sdl_torrent::read_file(&path)?;
                            crate::partpack::verify_share_files(&spec, &bytes, &interrupted)
                        })
                    })
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?;
                }
                Ok(())
            }
            .await;
            let _ = tx.send(outcome);
        });
        Self {
            id,
            result,
            end,
            cancel,
        }
    }

    pub fn poll(&mut self) -> Option<Result<(), String>> {
        match self.result.try_recv() {
            Ok(r) => Some(r),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(_) => Some(Err("Torrent removal interrupted".into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::torrents::{OwnShare, Reached, SharingLimits, share_end, sharing_limit_reached};
    use sdl_torrent::{Config, FileEntry, Torrents, librqbit};
    use std::time::Duration;

    fn legacy(root: &Path) -> TorrentSpec {
        serde_json::from_value(serde_json::json!({
            "hash":"0123456789012345678901234567890123456789",
            "folder":root, "files":null, "seeded_secs":58, "uploaded":10
        }))
        .unwrap()
    }

    #[test]
    fn share_policy_restores_old_rows_and_counts_only_active_idle_time() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = legacy(dir.path());
        let global = SharingLimits {
            ratio: Some(1.0),
            ..Default::default()
        };
        assert_eq!(share_end(&s), ShareEnd::Stop);
        assert_eq!(
            sharing_limit_reached(&s, 10, global),
            Some(Reached::Ratio(1.))
        );
        s.share = Some(OwnShare {
            idle_minutes: Some(1),
            then: ShareEnd::Remove,
            ..Default::default()
        });
        s.account(0, true, 59);
        s.account(0, false, 300);
        assert_eq!(sharing_limit_reached(&s, 10, global), None);
        s.account(1, true, 1);
        assert_eq!(s.idle_secs, 0);
        s.account(0, true, 59);
        let path = dir.path().join("state.json");
        fs::write(&path, serde_json::to_vec(&s).unwrap()).unwrap();
        let mut restored: TorrentSpec = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(s, restored);
        restored.account(0, true, 1);
        assert_eq!(
            sharing_limit_reached(&restored, 10, global),
            Some(Reached::Idle(60))
        );
        assert_eq!(share_end(&restored), ShareEnd::Remove);
        restored.share = Some(OwnShare {
            minutes: Some(2),
            ratio: Some(150),
            ..Default::default()
        });
        assert_eq!(
            sharing_limit_reached(&restored, 10, global),
            Some(Reached::Time(178))
        );
        restored.account(u64::MAX, true, u64::MAX);
        assert_eq!(restored.uploaded, u64::MAX);
        assert_eq!(restored.seeded_secs, u64::MAX);
        assert!(matches!(
            sharing_limit_reached(&restored, u64::MAX / 2, global),
            Some(Reached::Ratio(_))
        ));
        restored.share = Some(OwnShare::default());
        assert_eq!(sharing_limit_reached(&restored, 10, global), None);
    }

    fn entry(path: &str) -> FileEntry {
        FileEntry {
            path: path.into(),
            size: 4,
            padding: false,
        }
    }

    fn ownership_dir() -> tempfile::TempDir {
        // macOS can put TMPDIR under /var, a symlink to /private/var.
        // Resolve the test fixture's parent before safe_path checks every ancestor.
        tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn share_cleanup_rejects_a_symlinked_ancestor() {
        let dir = ownership_dir();
        let real = dir.path().join("real");
        let link = dir.path().join("link");
        fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let entries = [entry("item")];
        let stop = Mutex::new(false);
        assert!(reserve(&legacy(&link), &entries, &stop).is_empty());
        assert!(!real.join("item").exists());
        assert_eq!(reserve(&legacy(&real), &entries, &stop).len(), 1);
    }

    #[test]
    fn share_cleanup_respects_cancellation_selection_and_ownership() {
        let dir = ownership_dir();
        let root = dir.path();
        let mut s = legacy(root);
        fs::write(root.join("old"), b"keep").unwrap();
        let entries = ["new", "old", "skipped", "changed", "../outside"].map(entry);
        assert!(reserve(&s, &entries, &Mutex::new(true)).is_empty());
        assert!(!root.join("new").exists());
        s.owned = reserve(&s, &entries, &Mutex::new(false));
        assert_eq!(s.owned.len(), 3);
        for name in ["new", "skipped", "changed"] {
            fs::write(root.join(name), b"data").unwrap();
        }
        fs::write(root.join("changed"), b"changed").unwrap();
        s.files = Some(vec![0, 1, 3]);
        let mut bad = s.clone();
        bad.owned[2].path = root.join("../outside");
        assert!(delete_owned(&bad, || Ok(())).is_err());
        assert!(root.join("new").exists());
        delete_owned(&s, || Ok(())).unwrap();
        delete_owned(&s, || Ok(())).unwrap();
        assert!(!root.join("new").exists());
        assert_eq!(fs::read(root.join("old")).unwrap(), b"keep");
        assert_eq!(fs::read(root.join("skipped")).unwrap(), b"data");
        assert_eq!(fs::read(root.join("changed")).unwrap(), b"changed");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn share_actions_release_real_finished_torrents() {
        for end in [ShareEnd::Stop, ShareEnd::Remove, ShareEnd::RemoveWithFiles] {
            let dir = ownership_dir();
            let root = dir.path().join("data");
            let seed = dir.path().join("seed");
            fs::create_dir(&seed).unwrap();
            fs::write(seed.join("item"), b"data").unwrap();
            let meta = librqbit::create_torrent(
                &seed,
                librqbit::CreateTorrentOptions {
                    name: Some("set"),
                    trackers: Vec::new(),
                    piece_length: Some(16384),
                },
                &librqbit::spawn_utils::BlockingSpawner::new(1),
            )
            .await
            .unwrap()
            .as_bytes()
            .unwrap();
            let file = dir.path().join("meta.torrent");
            fs::write(&file, &meta).unwrap();
            let mut s = legacy(&root);
            s.owned = reserve(
                &s,
                &sdl_torrent::files_from_bytes(&meta).unwrap(),
                &Mutex::new(false),
            );
            assert_eq!(s.owned.len(), 1, "expected one reserved file in {root:?}");
            let path = s.owned[0].path.clone();
            fs::write(&path, b"data").unwrap();
            let t = Arc::new(
                Torrents::start(Config {
                    offline: true,
                    dht: false,
                    ..Config::new(dir.path().join("state"))
                })
                .await
                .unwrap(),
            );
            s.hash = librqbit::torrent_from_bytes(&meta)
                .unwrap()
                .info_hash
                .as_string();
            fs::write(&path, b"edit").unwrap();
            assert!(
                crate::partpack::verify_share_files(&s, &meta, &AtomicBool::new(false)).is_err()
            );
            assert!(
                crate::partpack::verify_share_files(&s, &meta, &AtomicBool::new(true)).is_err()
            );
            fs::write(&path, b"data").unwrap();
            s.hash = t.add(&meta, &root, None, Vec::new(), false).await.unwrap();
            s.share = Some(OwnShare {
                minutes: Some(1),
                then: end,
                ..Default::default()
            });
            tokio::time::timeout(Duration::from_secs(15), async {
                while t.stats(&s.hash).unwrap().phase != sdl_torrent::Phase::Finished {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                s.account(0, true, 2);
                assert_eq!(
                    sharing_limit_reached(&s, 4, SharingLimits::default()),
                    Some(Reached::Time(60))
                );
                let mut job = Ending::start(
                    &tokio::runtime::Handle::current(),
                    1,
                    Some(t.clone()),
                    s.clone(),
                    share_end(&s),
                    Some(file),
                );
                loop {
                    if let Some(result) = job.poll() {
                        result.unwrap();
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap();
            assert!(!t.has(&s.hash));
            assert_eq!(path.exists(), end != ShareEnd::RemoveWithFiles);
            t.stop().await;
        }
    }
}
