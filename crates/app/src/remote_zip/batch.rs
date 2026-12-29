//! Selection, path checks and per-entry resume adapted from anefzaoui/misterdownloadmanager
//! crates/engine/src/remotezip.rs (1783656), GPL-3.0-or-later, modified 2026-12-20.
use super::{CancellationToken, Entry, Handle, PathBuf, RequestParts, Url, remote_zip};
use sdl_engine::limiter::Limiter;
use sdl_tools::video::{Progress, State};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Read};
use std::path::Path;
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pick {
    pub files: Vec<File>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct File {
    pub name: String,
    size: u64,
    crc32: u32,
}

fn plain_path(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 4096
        && name.split('/').count() <= 128
        && !name.starts_with('/')
        && name.split('/').all(|p| {
            !p.is_empty() && !p.contains([':', '\\']) && sdl_engine::naming::sanitize(p) == p
        })
}

impl Pick {
    pub fn new<'a>(entries: impl Iterator<Item = &'a Entry>) -> Result<Self, String> {
        let mut files = Vec::new();
        for e in entries {
            if !e.downloadable {
                return Err(format!("Unavailable ZIP entry: {}", e.name));
            }
            files.push(File {
                name: e.name.clone(),
                size: e.size,
                crc32: e.crc32,
            });
        }
        let pick = Self { files };
        pick.total()?;
        Ok(pick)
    }

    pub fn total(&self) -> Result<u64, String> {
        if self.files.is_empty() {
            return Err("No ZIP entries selected.".into());
        }
        let mut names = HashSet::new();
        let mut total = 0u64;
        for file in &self.files {
            let name = file.name.to_lowercase();
            if !plain_path(&file.name) || !names.insert(name) {
                return Err(format!("Unsafe or conflicting ZIP path: {}", file.name));
            }
            total = total
                .checked_add(file.size)
                .ok_or("ZIP selection too large.")?;
        }
        for name in &names {
            for (i, _) in name.match_indices('/') {
                if names.contains(&name[..i]) {
                    return Err(format!("Conflicting ZIP path: {name}"));
                }
            }
        }
        Ok(total)
    }
}

fn destination(folder: &Path, name: &str) -> io::Result<PathBuf> {
    let mut path = folder.to_owned();
    let mut parts = name.split('/').peekable();
    while let Some(part) = parts.next() {
        path.push(part);
        if parts.peek().is_some() {
            match fs::create_dir(&path) {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                _ => {}
            }
            let meta = path.symlink_metadata()?;
            if !meta.is_dir() || crate::listbackup::is_link(&meta) {
                return Err(io::Error::other("Unsafe ZIP destination directory."));
            }
        }
    }
    Ok(path)
}

// The published files are the checkpoint, including after a crash before history was saved.
fn completed(path: &Path, file: &File, cancel: &CancellationToken) -> io::Result<bool> {
    let meta = match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        result => result?,
    };
    let conflict = || io::Error::other(format!("Destination already exists: {}", path.display()));
    if !meta.is_file() || crate::listbackup::is_link(&meta) || meta.len() != file.size {
        return Err(conflict());
    }
    let mut input = fs::File::open(path)?;
    let mut hash = crc32fast::Hasher::new();
    let mut buf = [0; 32768];
    loop {
        if cancel.is_cancelled() {
            return Err(io::Error::other("Cancelled"));
        }
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    if hash.finalize() != file.crc32 {
        return Err(conflict());
    }
    Ok(true)
}

pub struct Run {
    pub url: Url,
    pub cancel: CancellationToken,
    pub limit: Arc<Limiter>,
    view: Arc<Mutex<Progress>>,
}

impl Run {
    pub fn start(rt: &Handle, url: Url, parts: RequestParts, folder: PathBuf, pick: Pick) -> Self {
        let view = Arc::new(Mutex::new(Progress {
            state: State::Running,
            downloaded: 0,
            total: pick.total().ok(),
            speed: 0.,
            events: vec![],
            side_files: vec![],
            sub_problems: vec![],
            preview: None,
        }));
        let cancel = CancellationToken::new();
        let limit = Arc::new(Limiter::new(parts.opts.speed_limit));
        let run = Self {
            url: url.clone(),
            cancel: cancel.clone(),
            limit: limit.clone(),
            view: view.clone(),
        };
        let handle = rt.clone();
        let worker_cancel = cancel.clone();
        let progress = view.clone();
        let worker = rt.spawn_blocking(move || {
            pick.total()?;
            let (mut archive, entries) = remote_zip::list_limited(
                handle,
                url,
                parts.headers,
                parts.opts,
                worker_cancel.clone(),
                limit,
            )?;
            fetch(
                &pick,
                &folder,
                &entries,
                &worker_cancel,
                |entry, path, base| {
                    remote_zip::save_new(&mut archive, entry.index, path, &worker_cancel, |n| {
                        progress.lock().unwrap().downloaded = base + n;
                    })
                },
                |n| progress.lock().unwrap().downloaded = n,
            )?;
            Ok::<_, String>(folder)
        });
        rt.spawn(async move {
            let result = worker.await.map_err(|e| e.to_string()).and_then(|r| r);
            view.lock().unwrap().state = match result {
                Ok(folder) => State::Done(folder),
                Err(_) if cancel.is_cancelled() => State::Stopped,
                Err(e) => State::Failed(e),
            };
        });
        run
    }

    pub fn progress(&self) -> Progress {
        self.view.lock().unwrap().clone()
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

fn fetch(
    pick: &Pick,
    folder: &Path,
    entries: &[Entry],
    cancel: &CancellationToken,
    mut save: impl FnMut(&Entry, &Path, u64) -> Result<(), String>,
    mut report: impl FnMut(u64),
) -> Result<(), String> {
    let meta = folder.symlink_metadata().map_err(|e| e.to_string())?;
    if !meta.is_dir() || crate::listbackup::is_link(&meta) {
        return Err("Unsafe destination folder.".into());
    }
    let mut listing = HashMap::new();
    for e in entries {
        listing
            .entry(&e.name)
            .and_modify(|v| *v = None)
            .or_insert(Some(e));
    }
    let mut files = Vec::with_capacity(pick.files.len());
    for file in &pick.files {
        let entry = listing
            .get(&file.name)
            .copied()
            .flatten()
            .filter(|e| e.downloadable && e.size == file.size && e.crc32 == file.crc32)
            .ok_or_else(|| format!("ZIP entry changed, missing or ambiguous: {}", file.name))?;
        files.push((file, entry));
    }
    let mut base = 0;
    let mut pending = Vec::new();
    for (file, entry) in files {
        if cancel.is_cancelled() {
            return Err("Cancelled".into());
        }
        let path = destination(folder, &file.name).map_err(|e| e.to_string())?;
        if completed(&path, file, cancel).map_err(|e| e.to_string())? {
            base += file.size;
        } else {
            pending.push((entry, path));
        }
    }
    report(base);
    for (entry, path) in pending {
        if cancel.is_cancelled() {
            return Err("Cancelled".into());
        }
        // Check again after potentially long transfers of earlier entries.
        destination(folder, &entry.name).map_err(|e| e.to_string())?;
        if let Err(error) = save(entry, &path, base) {
            report(base);
            return Err(format!("{}: {error}", entry.name));
        }
        base += entry.size;
        report(base);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sdl_labserver::{Config, LabServer};
    use std::io::Write;

    #[test]
    fn rejects_unsafe_colliding_and_oversized_selections() {
        let file = |name: &str, size| File {
            name: name.into(),
            size,
            crc32: 0,
        };
        for name in [
            "",
            "/abs",
            "../escape",
            "a/../b",
            "a\\b",
            "C:/drive",
            "a//b",
            "NUL.txt",
            "a./b",
            "x:y",
        ] {
            assert!(
                Pick {
                    files: vec![file(name, 0)]
                }
                .total()
                .is_err(),
                "{name}"
            );
        }
        for name in ["A", "a/b"] {
            assert!(
                Pick {
                    files: vec![file("a", 0), file(name, 0)]
                }
                .total()
                .is_err()
            );
        }
        assert!(
            Pick {
                files: vec![file("a", u64::MAX), file("b", 1)]
            }
            .total()
            .is_err()
        );
        assert_eq!(
            Pick {
                files: vec![file("a", 1 << 34), file("b", 1)]
            }
            .total(),
            Ok((1 << 34) + 1)
        );
    }

    async fn finish(run: &Run) -> Progress {
        tokio::time::timeout(std::time::Duration::from_secs(20), async {
            loop {
                let p = run.progress();
                if p.state != State::Running {
                    return p;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn several_files_in_one_go_and_a_resume_skips_those_done() {
        let input = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().to_owned();
        let mut writer =
            zip::ZipWriter::new(fs::File::create(input.path().join("files.zip")).unwrap());
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, size) in [
            ("first", 256000),
            ("skip", 320000),
            ("sub/next", 300000),
            ("empty", 0),
        ] {
            writer.start_file(name, stored).unwrap();
            writer.write_all(&vec![42; size]).unwrap();
        }
        drop(writer.finish().unwrap());
        let server = LabServer::start(Config {
            files: Some(input.path().to_owned()),
            faults: sdl_labserver::Faults {
                fail_first: Some(1),
                ..Default::default()
            },
            ..Default::default()
        })
        .await
        .unwrap();
        let url = Url::parse(&server.url("/files/files.zip")).unwrap();
        let rt = Handle::current();
        let source = url.clone();
        let target = folder.clone();
        let pick = rt
            .spawn_blocking(move || {
                let cancel = CancellationToken::new();
                let (mut archive, entries) = remote_zip::list(
                    Handle::current(),
                    source,
                    Default::default(),
                    Default::default(),
                    cancel.clone(),
                )
                .unwrap();
                let pick = Pick::new(entries.iter().filter(|e| e.name != "skip")).unwrap();
                let occupied = target.join("occupied");
                fs::write(&occupied, b"keep").unwrap();
                let token = CancellationToken::new();
                assert!(
                    remote_zip::save_new(&mut archive, entries[0].index, &occupied, &token, |_| {})
                        .is_err()
                );
                assert_eq!(fs::read(&occupied).unwrap(), b"keep");
                fs::remove_file(occupied).unwrap();
                let mut calls = 0;
                let result = fetch(
                    &pick,
                    &target,
                    &entries,
                    &cancel,
                    |entry, path, _| {
                        calls += 1;
                        remote_zip::save_new(&mut archive, entry.index, path, &cancel, |_| {
                            if calls == 2 {
                                cancel.cancel();
                            }
                        })
                    },
                    |_| {},
                );
                assert!(result.is_err());
                assert_eq!(calls, 2);

                assert_eq!(fs::read_dir(target.join("sub")).unwrap().count(), 0);
                pick
            })
            .await
            .unwrap();
        assert_eq!(fs::read(folder.join("first")).unwrap(), vec![42; 256000]);
        let mut item = crate::model::Item::new(
            1,
            url.clone(),
            folder.clone(),
            crate::model::Category::General,
        );
        item.zip_pick = Some(pick);
        let restored: crate::model::Item =
            serde_json::from_slice(&serde_json::to_vec(&item).unwrap()).unwrap();
        let pick = restored.zip_pick.unwrap();
        let start = |pick| {
            Run::start(
                &rt,
                url.clone(),
                RequestParts {
                    headers: Default::default(),
                    opts: Default::default(),
                },
                folder.clone(),
                pick,
            )
        };
        assert!(
            server
                .log()
                .iter()
                .filter(|r| r.range.as_deref() == Some("bytes=0-0"))
                .count()
                >= 2
        );
        let before = server.log().len();
        let done = finish(&start(pick.clone())).await;
        assert_eq!(done.state, State::Done(folder.clone()));
        assert_eq!(done.downloaded, 556000);
        assert_eq!(done.total, Some(556000));
        assert_eq!(fs::read(folder.join("sub/next")).unwrap(), vec![42; 300000]);
        assert_eq!(fs::metadata(folder.join("empty")).unwrap().len(), 0);
        assert!(!folder.join("skip").exists());
        assert!(
            server.log()[before..]
                .iter()
                .all(|r| r.range.as_deref() != Some("bytes=65536-131071"))
        );
        fs::write(folder.join("first"), vec![43; 256000]).unwrap();
        assert!(matches!(
            finish(&start(pick.clone())).await.state,
            State::Failed(_)
        ));
        assert_eq!(fs::read(folder.join("first")).unwrap(), vec![43; 256000]);
        let mut changed = pick;
        changed.files[0].crc32 ^= 1;
        assert!(
            matches!(finish(&start(changed)).await.state,State::Failed(e) if e.contains("changed"))
        );
    }
}
