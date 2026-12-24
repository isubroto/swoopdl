//! Transfer BitTorrent v1 pieces. The receiving session rechecks the new folder.
//! Each piece has a presence byte and, when present, the exact verified payload.
//! Paths come only from locally validated metainfo. No peer/session database moves.
use super::*;
use crate::torrents::TorrentSpec;
use sdl_torrent::{FileEntry, MAX_TORRENT_FILE};
use sha1::Sha1;
use tempfile::TempDir;

pub(super) const MAGIC: &[u8; 8] = b"SDLTORR\x01";
const MAX_PIECE: u64 = 64 << 20;
const MAX_FILES: usize = 65536;

struct Layout {
    hash: String,
    files: Vec<FileEntry>,
    starts: Vec<u64>,
    selected: Vec<bool>,
    total: u64,
    wanted: u64,
    piece: u64,
    hashes: Vec<[u8; 20]>,
}

impl Layout {
    fn parse(bytes: &[u8], selection: Option<&[usize]>) -> io::Result<Self> {
        let bad = || invalid("Invalid or unsupported torrent layout");
        let files = sdl_torrent::files_from_bytes(bytes).map_err(|_| bad())?;
        if files.is_empty() || files.len() > MAX_FILES {
            return Err(bad());
        }
        let meta = sdl_torrent::librqbit::torrent_from_bytes(bytes).map_err(|_| bad())?;
        let hash = meta.info_hash.as_string();
        let piece = u64::from(meta.info.data.piece_length);
        if !(1..=MAX_PIECE).contains(&piece) {
            return Err(bad());
        }
        let mut selected = vec![false; files.len()];
        if let Some(indices) = selection {
            for &i in indices {
                if i >= files.len() || selected[i] || files[i].padding {
                    return Err(bad());
                }
                selected[i] = true;
            }
        } else {
            for (entry, flag) in files.iter().zip(&mut selected) {
                *flag = !entry.padding;
            }
        }
        let mut total = 0u64;
        let mut wanted = 0;
        let mut starts = Vec::new();
        let mut names = std::collections::HashSet::new();
        for (file, &chosen) in files.iter().zip(&selected) {
            if file
                .path
                .components()
                .any(|c| !matches!(c, std::path::Component::Normal(_)))
                || (!file.padding && !names.insert(path_key(&file.path)))
            {
                return Err(bad());
            }
            starts.push(total);
            total = total
                .checked_add(file.size)
                .filter(|n| *n <= MAX_SIZE)
                .ok_or_else(bad)?;
            if chosen {
                wanted += file.size;
            }
        }
        let count = total.div_ceil(piece);
        if wanted == 0 || count > MAX_TORRENT_FILE / 20 {
            return Err(bad());
        }
        let hashes = (0..count)
            .map(|i| {
                meta.info
                    .data
                    .get_hash(i as u32)
                    .and_then(|h| h.try_into().ok())
                    .ok_or_else(bad)
            })
            .collect::<io::Result<Vec<_>>>()?;
        Ok(Self {
            hash,
            files,
            starts,
            selected,
            total,
            wanted,
            piece,
            hashes,
        })
    }

    // A piece can straddle selected files, unselected neighbours and padding.
    fn visit(
        &self,
        start: u64,
        buf: &mut [u8],
        mut f: impl FnMut(&FileEntry, u64, &mut [u8]) -> io::Result<()>,
    ) -> io::Result<u64> {
        let end = start + buf.len() as u64;
        let mut chosen = 0;
        let first = self
            .starts
            .partition_point(|&n| n <= start)
            .saturating_sub(1);
        for i in first..self.files.len() {
            let at = self.starts[i];
            if at >= end {
                break;
            }
            let file = &self.files[i];
            let from = start.max(at);
            let to = end.min(at + file.size);
            if to <= from {
                continue;
            }
            let slice = &mut buf[(from - start) as usize..(to - start) as usize];
            if file.padding {
                slice.fill(0)
            } else {
                f(file, from - at, slice)?;
                if self.selected[i] {
                    chosen += to - from;
                }
            }
        }
        Ok(chosen)
    }

    fn pieces(
        &self,
        copy: &Copying,
        mut transfer: impl FnMut(u64, &mut [u8], &[u8; 20]) -> io::Result<u64>,
    ) -> io::Result<u64> {
        copy.total.store(self.total, Ordering::Relaxed);
        let mut buffer = vec![0; self.piece.min(self.total) as usize];
        let mut received = 0;
        for (i, hash) in self.hashes.iter().enumerate() {
            copy.check()?;
            let at = i as u64 * self.piece;
            let len = (self.total - at).min(self.piece);
            received += transfer(at, &mut buffer[..len as usize], hash)?;
            copy.done.fetch_add(len, Ordering::Relaxed);
        }
        if received == 0 || received >= self.wanted {
            return Err(invalid("No verified partial torrent to transfer"));
        }
        Ok(received)
    }
}

/// Check the selected files against the original pieces before automatic removal.
/// A boundary piece may include bytes from a neighbouring file.
pub(crate) fn verify_share_files(
    spec: &TorrentSpec,
    meta: &[u8],
    cancel: &std::sync::atomic::AtomicBool,
) -> io::Result<()> {
    let layout = Layout::parse(meta, spec.files.as_deref())?;
    if layout.hash != spec.hash || is_link(&spec.folder.symlink_metadata()?) {
        return Err(invalid("Torrent source changed"));
    }
    for file in &spec.owned {
        if layout.files.get(file.index).is_none_or(|entry| {
            entry.padding || spec.folder.join(&entry.path) != file.path || entry.size != file.size
        }) {
            return Err(invalid("Torrent files changed"));
        }
    }
    let mut buf = vec![0; layout.piece.min(layout.total) as usize];
    let mut verified = 0;
    for (i, hash) in layout.hashes.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let at = i as u64 * layout.piece;
        let piece = &mut buf[..(layout.total - at).min(layout.piece) as usize];
        if layout.visit(at, piece, |_, _, _| Ok(()))? == 0 {
            continue;
        }
        let chosen = layout.visit(at, piece, |file, offset, slice| {
            let mut input = source_file(&spec.folder, &file.path)?;
            input.seek(SeekFrom::Start(offset))?;
            input.read_exact(slice)
        })?;
        if Sha1::digest(&*piece)[..] != hash[..] {
            return Err(invalid("Torrent data changed. Files kept."));
        }
        verified += chosen;
    }
    if verified != layout.wanted {
        return Err(invalid("Incomplete torrent. Files kept."));
    }
    Ok(())
}

fn source_file(root: &Path, path: &Path) -> io::Result<File> {
    let mut parent = root.to_owned();
    for c in path.parent().unwrap_or(Path::new("")).components() {
        parent.push(c);
        if is_link(&parent.symlink_metadata()?) {
            return Err(invalid("Torrent folder contains a link"));
        }
    }
    regular(&root.join(path))
}

pub(super) fn export(spec: &TorrentSpec, to: &Path, copy: &Copying) -> io::Result<()> {
    if spec.hash.len() != 40 || !spec.hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid("Invalid torrent hash"));
    }
    let path = crate::torrents::torrent_file(&spec.hash)
        .ok_or_else(|| invalid("Missing torrent folder"))?;
    pack(spec, &sdl_torrent::read_file(&path)?, to, copy)
}

fn pack(spec: &TorrentSpec, meta: &[u8], to: &Path, copy: &Copying) -> io::Result<()> {
    let layout = Layout::parse(meta, spec.files.as_deref())?;
    if layout.hash != spec.hash || is_link(&spec.folder.symlink_metadata()?) || has_files(to) {
        return Err(invalid("Torrent source changed or destination in use"));
    }
    let selection = if spec.priorities.is_empty() {
        serde_json::to_vec(&spec.files)?
    } else {
        serde_json::to_vec(&serde_json::json!({
            "files": spec.files, "priorities": spec.priorities
        }))?
    };
    if selection.len() as u64 > MAX_MANIFEST {
        return Err(invalid("Oversized torrent selection"));
    }
    let mut out = NamedTempFile::new_in(folder(to)?)?;
    let mut digest = Sha256::new();
    let mut emit = |bytes: &[u8]| -> io::Result<()> {
        digest.update(bytes);
        out.write_all(bytes)
    };
    emit(MAGIC)?;
    for bytes in [meta, selection.as_slice()] {
        emit(&(bytes.len() as u32).to_le_bytes())?;
        emit(bytes)?;
    }
    layout.pieces(copy, |at, buf, hash| {
        let read = layout.visit(at, buf, |file, offset, slice| {
            let mut input = source_file(&spec.folder, &file.path)?;
            input.seek(SeekFrom::Start(offset))?;
            input.read_exact(slice)
        });
        let count = match read {
            Ok(n) => n,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::UnexpectedEof
                ) =>
            {
                0
            }
            Err(e) => return Err(e),
        };
        if count == 0 || Sha1::digest(&*buf)[..] != hash[..] {
            emit(&[0])?;
            return Ok(0);
        }
        emit(&[1])?;
        emit(buf)?;
        Ok(count)
    })?;
    out.write_all(&digest.finalize())?;
    out.as_file().sync_all()?;
    copy.check()?;
    out.persist_noclobber(to).map_err(|e| e.error)?;
    Ok(())
}

pub struct Imported {
    dir: TempDir,
    meta: Vec<u8>,
    layout: Layout,
    selection: Option<Vec<usize>>,
    priorities: Vec<u8>,
    received: u64,
}

pub(super) fn unpack(mut input: File, parent: &Path, copy: &Copying) -> io::Result<Imported> {
    if !parent.is_absolute() || !parent.is_dir() {
        return Err(invalid("Choose an existing folder"));
    }
    let mut digest = Sha256::new_with_prefix(MAGIC);
    let mut block = |max: u64| -> io::Result<Vec<u8>> {
        let mut size = [0; 4];
        input.read_exact(&mut size)?;
        digest.update(size);
        let n = u32::from_le_bytes(size) as u64;
        if n > max {
            return Err(invalid("Oversized torrent metadata"));
        }
        let mut bytes = vec![0; n as usize];
        input.read_exact(&mut bytes)?;
        digest.update(&bytes);
        Ok(bytes)
    };
    let meta = block(MAX_TORRENT_FILE)?;
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Selection {
        Legacy(Option<Vec<usize>>),
        Ranked {
            files: Option<Vec<usize>>,
            priorities: Vec<u8>,
        },
    }
    let (selection, priorities) = match serde_json::from_slice(&block(MAX_MANIFEST)?)? {
        Selection::Legacy(files) => (files, Vec::new()),
        Selection::Ranked { files, priorities } => (files, priorities),
    };
    let layout = Layout::parse(&meta, selection.as_deref())?;
    if priorities.len() > layout.files.len() || priorities.iter().any(|&level| level > 2) {
        return Err(invalid("Invalid torrent priorities"));
    }
    let dir = tempfile::Builder::new()
        .prefix("Swoopdl-torrent-")
        .tempdir_in(parent)?;
    let mut created = std::collections::HashSet::new();
    let received = layout.pieces(copy, |at, buf, hash| {
        let mut flag = [0];
        input.read_exact(&mut flag)?;
        digest.update(flag);
        if flag == [0] {
            return Ok(0);
        }
        if flag != [1] {
            return Err(invalid("Invalid torrent piece marker"));
        }
        input.read_exact(buf)?;
        digest.update(&*buf);
        if Sha1::digest(&*buf)[..] != hash[..] {
            return Err(invalid("Damaged torrent piece"));
        }
        layout.visit(at, buf, |file, offset, slice| {
            let path = dir.path().join(&file.path);
            let first = created.insert(path.clone());
            if first {
                std::fs::create_dir_all(path.parent().unwrap())?;
            }
            let mut output = File::options().create_new(first).write(true).open(&path)?;
            if first {
                sdl_engine::state::prepare_sparse(&output, file.size)?;
                #[cfg(windows)]
                crate::win32::mark_downloaded(&path, "https://torrent.invalid/", None);
                #[cfg(unix)]
                crate::unix::mark_downloaded(&path, "https://torrent.invalid/", None);
            }
            output.seek(SeekFrom::Start(offset))?;
            output.write_all(slice)
        })
    })?;
    let mut signature = [0; 32];
    input.read_exact(&mut signature)?;
    if digest.finalize()[..] != signature || input.read(&mut [0])? != 0 {
        return Err(invalid("Damaged torrent package"));
    }
    for path in created {
        copy.check()?;
        File::options().write(true).open(path)?.sync_all()?;
    }
    Ok(Imported {
        dir,
        meta,
        layout,
        selection,
        priorities,
        received,
    })
}

impl Imported {
    pub(super) fn commit(
        self,
        id: u64,
        items: &mut Vec<Item>,
        save: impl FnOnce(&[Item]) -> io::Result<()>,
    ) -> io::Result<()> {
        let path = crate::torrents::torrent_file(&self.layout.hash)
            .ok_or_else(|| invalid("Missing torrent folder"))?;
        self.publish(id, items, save, &path)
    }

    fn publish(
        self,
        id: u64,
        items: &mut Vec<Item>,
        save: impl FnOnce(&[Item]) -> io::Result<()>,
        path: &Path,
    ) -> io::Result<()> {
        let hash = &self.layout.hash;
        if items
            .iter()
            .any(|i| i.torrent.as_ref().is_some_and(|t| t.hash == *hash))
        {
            return Err(invalid("Torrent already in the list"));
        }
        let root = self.dir.path();
        let mut files = self.layout.files.iter().filter(|f| !f.padding);
        let first = files.next().ok_or_else(|| invalid("Empty torrent"))?;
        let dest = if files.next().is_none() {
            root.join(&first.path)
        } else {
            root.to_owned()
        };
        let name = dest.file_name().unwrap_or_default().to_string_lossy();
        let mut item = Item::new(
            id,
            crate::torrents::magnet_url(hash, &name),
            dest.clone(),
            Category::of(&name),
        );
        item.size = Some(self.layout.wanted);
        item.downloaded = self.received;
        item.resumable = Some(true);
        item.status = Status::Stopped;
        item.torrent = Some(TorrentSpec {
            hash: hash.clone(),
            priorities: self.priorities,
            files: self.selection,
            folder: root.to_owned(),
            uploaded: 0,
            seeded_secs: 0,
            share: None,
            idle_secs: 0,
            resume_required: false,
            owned: Vec::new(),
            peers: 0,
            up_speed: 0.,
            upload_limit: None,
            in_order: false,
            ends_first: true,
        });
        let parent = path
            .parent()
            .ok_or_else(|| invalid("Missing metadata folder"))?;
        std::fs::create_dir_all(parent)?;
        let mut saved = NamedTempFile::new_in(parent)?;
        saved.write_all(&self.meta)?;
        saved.as_file().sync_all()?;
        let created = match saved.persist_noclobber(path) {
            Ok(_) => true,
            Err(e)
                if e.error.kind() == io::ErrorKind::AlreadyExists
                    && sdl_torrent::read_file(path)? == self.meta =>
            {
                false
            }
            Err(e) => return Err(e.error),
        };
        items.push(item);
        if let Err(e) = save(items) {
            items.pop();
            if created {
                let _ = std::fs::remove_file(path);
            }
            return Err(e);
        }
        let _ = self.dir.keep();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sdl_torrent::{Config, Phase, Torrents, librqbit};
    use std::{fs, time::Duration};

    fn config(path: PathBuf) -> Config {
        Config {
            offline: true,
            dht: false,
            ..Config::new(path)
        }
    }

    async fn complete(host: &Torrents, hash: &str) {
        tokio::time::timeout(Duration::from_secs(30), async {
            while host.stats(hash).unwrap().phase != Phase::Finished {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn verified_pieces_move_and_finish_from_a_real_peer() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let seed = root.join("seed");
        let partial = root.join("partial");
        fs::create_dir(&seed).unwrap();
        fs::create_dir(&partial).unwrap();
        for (file, n) in [("a.bin", 113_000), ("b.bin", 157_000)] {
            let bytes: Vec<_> = (0..n).map(|i| (i % 251) as u8).collect();
            fs::write(seed.join(file), &bytes).unwrap();
            let mut unfinished = bytes;
            unfinished[24000..54000].fill(0);
            fs::write(partial.join(file), unfinished).unwrap();
        }
        let meta = librqbit::create_torrent(
            &seed,
            librqbit::CreateTorrentOptions {
                name: Some("seed"),
                trackers: Vec::new(),
                piece_length: Some(16384),
            },
            &librqbit::spawn_utils::BlockingSpawner::new(1),
        )
        .await
        .unwrap()
        .as_bytes()
        .unwrap()
        .to_vec();
        let seeder = Torrents::start(config(root.join("s1"))).await.unwrap();
        let hash = seeder.add(&meta, &seed, None, vec![], false).await.unwrap();
        complete(&seeder, &hash).await;
        let spec = TorrentSpec {
            hash: hash.clone(),
            priorities: vec![2],
            files: None,
            folder: partial,
            uploaded: 0,
            seeded_secs: 0,
            share: None,
            idle_secs: 0,
            resume_required: false,
            owned: Vec::new(),
            peers: 0,
            up_speed: 0.,
            upload_limit: None,
            in_order: false,
            ends_first: true,
        };
        let path = root.join("bundle.sdlpart");
        pack(&spec, &meta, &path, &Copying::default()).unwrap();
        let bytes = fs::read(&path).unwrap();
        assert!(bytes.len() < 270000);
        let restore = || {
            let mut input = File::open(&path)?;
            let mut magic = [0; 8];
            input.read_exact(&mut magic)?;
            assert_eq!(&magic, MAGIC);
            unpack(input, root, &Copying::default())
        };
        let mut damaged = bytes.clone();
        let end = damaged.len() - 33;
        damaged[end] ^= 1;
        fs::write(&path, damaged).unwrap();
        assert!(restore().is_err());
        fs::write(&path, &bytes).unwrap();
        let mut items = Vec::new();
        let torrent = root.join("meta.torrent");
        assert!(
            restore()
                .unwrap()
                .publish(
                    1,
                    &mut items,
                    |_| Err(io::Error::other("list failure")),
                    &torrent
                )
                .is_err()
        );
        assert!(!torrent.exists() && items.is_empty());
        restore()
            .unwrap()
            .publish(1, &mut items, |_| Ok(()), &torrent)
            .unwrap();
        assert!(
            restore()
                .unwrap()
                .publish(2, &mut items, |_| Ok(()), &torrent)
                .is_err()
        );
        let item = &items[0];
        assert_eq!(item.torrent.as_ref().unwrap().priorities, [2]);
        assert!(item.can_start() && item.downloaded > 0 && item.downloaded < 270000);
        let out = &item.torrent.as_ref().unwrap().folder;
        let leecher = Torrents::start(config(root.join("s2"))).await.unwrap();
        let restored = leecher
            .add(
                &fs::read(torrent).unwrap(),
                out,
                None,
                vec![seeder.listen_addr().unwrap()],
                false,
            )
            .await
            .unwrap();
        assert_eq!(restored, hash);
        complete(&leecher, &restored).await;
        for name in ["a.bin", "b.bin"] {
            assert!(fs::read(out.join(name)).unwrap() == fs::read(seed.join(name)).unwrap());
        }
    }
}
