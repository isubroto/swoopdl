//! Portable download-list backups. Restores merge metadata and never copy payload files.
//! Schedule and destination safeguards adapted from MDM's listbackup.rs at f8f341e.
//! Modified 2026-12-17 for SwoopDL. GPL-3.0-or-later.

use std::collections::{HashMap, HashSet};
use std::io::{self, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc;

use serde::{Deserialize, Serialize, Serializer, ser::SerializeSeq};
use tokio_util::sync::CancellationToken;

use crate::model::{Category, CustomCategory, Item, Status};
use crate::queue::{Queue, Schedule};

pub const FILE_NAME: &str = "swoopdl-download-list.json";
const VERSION: u32 = 1;
const MAX_BYTES: usize = 512 << 20;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Backup {
    swoopdl_download_list: u32,
    items: Vec<Item>,
    queues: Vec<Queue>,
    categories: Vec<CustomCategory>,
}

struct Rows<'a>(&'a [Item]);

impl Serialize for Rows<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(None)?;
        for item in self.0.iter().filter(|item| !item.context.private) {
            let mut row = serde_json::to_value(item).map_err(serde::ser::Error::custom)?;
            if item.site.is_some() || item.remote.is_some() {
                row["backup_history_only"] = true.into();
            }
            if let Some(remote) = row.get_mut("remote") {
                remote["account"] = 0.into();
                remote["transfer"] = serde_json::Value::Null;
            }
            if item.status == Status::Downloading {
                row["status"] = "Stopped".into();
            }
            // Request overrides can contain private header values and proxy addresses.
            if let Some(fields) = row.as_object_mut() {
                fields.remove("connection");
            }
            scrub_logins(&mut row);
            seq.serialize_element(&row)?;
        }
        seq.end()
    }
}

// URLs are retained for use on restore. Embedded user names and passwords are removed.
fn scrub_logins(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(s) if s.contains("://") && s.contains('@') => {
            if let Ok(mut url) = url::Url::parse(s)
                && (!url.username().is_empty() || url.password().is_some())
            {
                let _ = url.set_password(None);
                let _ = url.set_username("");
                *s = url.into();
            }
        }
        serde_json::Value::Object(fields) => fields.values_mut().for_each(scrub_logins),
        serde_json::Value::Array(values) => values.iter_mut().for_each(scrub_logins),
        _ => {}
    }
}

struct Limited<W> {
    inner: W,
    remaining: usize,
}

fn too_large() -> io::Error {
    invalid("The download list backup exceeds 512 MiB.")
}

impl<W: Write> Write for Limited<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.remaining {
            return Err(too_large());
        }
        let count = self.inner.write(bytes)?;
        self.remaining -= count;
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

pub fn snapshot(
    items: &[Item],
    queues: &[Queue],
    categories: &[CustomCategory],
) -> io::Result<(Vec<u8>, usize)> {
    #[derive(Serialize)]
    struct Outgoing<'a> {
        swoopdl_download_list: u32,
        items: Rows<'a>,
        queues: Vec<Queue>,
        categories: &'a [CustomCategory],
    }
    let ids: HashSet<_> = items
        .iter()
        .filter(|i| !i.context.private)
        .map(|i| i.id)
        .collect();
    let queues = queues
        .iter()
        .cloned()
        .map(|mut queue| {
            queue.items.retain(|id| ids.contains(id));
            switch_off(&mut queue.schedule);
            queue
        })
        .collect();
    let mut output = Limited {
        inner: Vec::new(),
        remaining: MAX_BYTES,
    };
    serde_json::to_writer(
        &mut output,
        &Outgoing {
            swoopdl_download_list: VERSION,
            items: Rows(items),
            queues,
            categories,
        },
    )
    .map_err(io::Error::other)?;
    Ok((output.inner, ids.len()))
}

fn cancelled(cancel: &CancellationToken) -> io::Result<()> {
    if cancel.is_cancelled() {
        Err(io::Error::other("Download list operation cancelled."))
    } else {
        Ok(())
    }
}

// The destination must be new. Staging beside it makes publication atomic and protects
// existing backups, the live download list, and other files selected by mistake.
fn save(path: &Path, bytes: &[u8], cancel: &CancellationToken) -> io::Result<()> {
    save_chunks(path, bytes.chunks(64 << 10), cancel)
}

fn save_chunks<'a>(
    path: &Path,
    chunks: impl IntoIterator<Item = &'a [u8]>,
    cancel: &CancellationToken,
) -> io::Result<()> {
    cancelled(cancel)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if let Some(profile) = sdl_ipc::data_dir()
        && let Ok(profile) = profile.canonicalize()
        && parent.canonicalize()?.starts_with(profile)
    {
        return Err(invalid(
            "Save the backup outside the SwoopDL profile folder.",
        ));
    }
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    for chunk in chunks {
        cancelled(cancel)?;
        temporary.write_all(chunk)?;
    }
    temporary.as_file().sync_all()?;
    cancelled(cancel)?;
    temporary
        .persist_noclobber(path)
        .map_err(|error| error.error)?;
    Ok(())
}

struct Input<'a> {
    file: std::fs::File,
    remaining: usize,
    cancel: &'a CancellationToken,
}

impl Read for Input<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        cancelled(self.cancel)?;
        let limit = buf.len().min(self.remaining.saturating_add(1));
        let count = self.file.read(&mut buf[..limit])?;
        self.remaining = self.remaining.checked_sub(count).ok_or_else(too_large)?;
        Ok(count)
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn load(path: &Path, cancel: &CancellationToken) -> io::Result<Backup> {
    use std::io::BufRead as _;

    let file = std::fs::File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(invalid("Choose a regular download list backup file."));
    }
    if metadata.len() > MAX_BYTES as u64 {
        return Err(too_large());
    }
    let mut input = BufReader::with_capacity(
        64 << 10,
        Input {
            file,
            remaining: MAX_BYTES,
            cancel,
        },
    );
    if input.fill_buf()?.starts_with(b"\xef\xbb\xbf") {
        input.consume(3);
    }
    let mut backup: Backup = serde_json::from_reader(input).map_err(io::Error::other)?;
    if backup.swoopdl_download_list != VERSION {
        return Err(invalid("Unsupported download list backup version."));
    }
    let mut ids = HashSet::new();
    for item in &mut backup.items {
        cancelled(cancel)?;
        if item.id == 0 || !ids.insert(item.id) {
            return Err(invalid(
                "The backup contains invalid or repeated download IDs.",
            ));
        }
        if let Some(torrent) = &item.torrent
            && (torrent.hash.len() != 40 || !torrent.hash.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(invalid("The backup contains an invalid torrent hash."));
        }
        // Scrub hand-edited or third-party backups as well.
        strip_login(&mut item.url);
        for mirror in &mut item.mirrors {
            strip_login(mirror);
        }
    }
    let mut categories = HashSet::new();
    if backup
        .categories
        .iter()
        .any(|c| c.id == 0 || c.name.trim().is_empty() || !categories.insert(c.id))
    {
        return Err(invalid("The backup contains invalid category definitions."));
    }
    let mut queues = HashSet::new();
    if backup
        .queues
        .iter()
        .any(|q| q.name.trim().is_empty() || !queues.insert(name_key(&q.name)))
    {
        return Err(invalid(
            "The backup contains invalid or repeated queue names.",
        ));
    }
    Ok(backup)
}

fn strip_login(url: &mut url::Url) {
    let _ = url.set_password(None);
    let _ = url.set_username("");
}

fn name_key(name: &str) -> String {
    name.trim().to_lowercase()
}

pub(crate) fn path_key(path: &Path) -> String {
    let path = path.to_string_lossy();
    if cfg!(windows) {
        path.replace('\\', "/").to_lowercase()
    } else {
        path.into_owned()
    }
}

fn item_key(item: &Item, path: &Path) -> (url::Url, String) {
    let mut url = item.url.clone();
    strip_login(&mut url);
    (url, path_key(path))
}

#[derive(PartialEq, Eq)]
pub struct Local {
    rows: Vec<LocalRow>,
    queues: Vec<Queue>,
    categories: Vec<CustomCategory>,
    next_id: u64,
    downloads: PathBuf,
}

#[derive(PartialEq, Eq)]
struct LocalRow {
    identity: (url::Url, String),
    dest: String,
    id: u64,
    package: Option<u64>,
}

impl Local {
    pub fn snapshot(
        items: &[Item],
        queues: &[Queue],
        categories: &[CustomCategory],
        next_id: u64,
        downloads: &Path,
    ) -> Self {
        Self {
            rows: items
                .iter()
                .map(|item| LocalRow {
                    identity: item_key(item, item.backup_origin.as_deref().unwrap_or(&item.dest)),
                    dest: path_key(&item.dest),
                    id: item.id,
                    package: item.package.as_ref().map(|package| package.id),
                })
                .collect(),
            queues: queues.to_vec(),
            categories: categories.to_vec(),
            next_id,
            downloads: downloads.to_owned(),
        }
    }
}

pub struct Plan {
    pub items: Vec<Item>,
    pub queues: Vec<Queue>,
    pub categories: Vec<CustomCategory>,
    pub next_id: u64,
    pub duplicates: usize,
    pub relocated: usize,
    pub history_only: usize,
}

impl Backup {
    pub fn count(&self) -> usize {
        self.items.len()
    }

    fn plan(self, local: &Local, cancel: &CancellationToken) -> io::Result<Plan> {
        let shut = Shut::now();
        let downloads = &local.downloads;
        let categories = &local.categories;
        let mut plan = Plan {
            items: Vec::new(),
            queues: local.queues.clone(),
            categories: categories.clone(),
            next_id: local.next_id.max(1),
            duplicates: 0,
            relocated: 0,
            history_only: 0,
        };
        let mut category_names: HashMap<_, _> = categories
            .iter()
            .map(|c| (name_key(&c.name), c.id))
            .collect();
        let mut category_ids: HashSet<_> = categories.iter().map(|c| c.id).collect();
        let mut category_map = HashMap::new();
        let mut next_category = 1;
        for mut category in self.categories {
            cancelled(cancel)?;
            let name = name_key(&category.name);
            let source = category.id;
            if let Some(&id) = category_names.get(&name) {
                category_map.insert(source, id);
                continue;
            }
            if category_ids.contains(&category.id) {
                while category_ids.contains(&next_category) {
                    next_category = next_category.checked_add(1).ok_or_else(ids_exhausted)?;
                }
                category.id = next_category;
            }
            category.folder = category
                .folder
                .filter(|folder| shut.existing_local_dir(Path::new(folder)));
            category_ids.insert(category.id);
            category_names.insert(name, category.id);
            category_map.insert(source, category.id);
            plan.categories.push(category);
        }

        let mut seen = HashSet::new();
        let mut taken = HashSet::new();
        let mut next_package = 1;
        for item in &local.rows {
            seen.insert(item.identity.clone());
            taken.insert(item.dest.clone());
            plan.next_id = plan.next_id.max(item.id.saturating_add(1));
            if let Some(package) = item.package {
                next_package = next_package.max(package.saturating_add(1));
            }
        }
        let mut destination_checks = HashMap::new();
        let mut packages = HashMap::new();
        let mut remap = HashMap::new();
        let mut suffixes = HashMap::new();
        let fallback = downloads.join("Restored downloads");
        let mut fallback_safe = None;
        for mut item in self.items {
            cancelled(cancel)?;
            let identity = item_key(&item, item.backup_origin.as_deref().unwrap_or(&item.dest));
            if !seen.insert(identity) {
                plan.duplicates += 1;
                continue;
            }
            if let Category::Custom(id) = item.category {
                item.category = category_map
                    .get(&id)
                    .map_or(Category::General, |&id| Category::Custom(id));
            }
            if item.status != Status::Complete {
                item.status = Status::Stopped;
            }
            item.backup_history_only |= item.remote.is_some();
            if let Some(remote) = &mut item.remote {
                // Account and transfer IDs only have meaning in the originating installation.
                remote.account = 0;
                remote.transfer = None;
            }
            // Refresh and repair snapshots carry machine-local authorization or file identity.
            item.archive_source = None;
            item.file_refresh = None;
            if let Some(gallery) = &mut item.gallery {
                gallery.use_browser_login = false;
            }
            if let Some(package) = &mut item.package {
                let id = match packages.entry(package.id) {
                    std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        let fresh = next_package;
                        next_package = next_package.checked_add(1).ok_or_else(ids_exhausted)?;
                        *entry.insert(fresh)
                    }
                };
                package.id = id;
                package.extract = false;
                package.delete_after = false;
            }
            let original = item.dest.clone();
            let available = |dir: &Path, checks: &mut HashMap<PathBuf, bool>| {
                *checks
                    .entry(dir.to_owned())
                    .or_insert_with(|| shut.existing_local_dir(dir))
            };
            let safe = shut.allows(&original)
                && original
                    .parent()
                    .is_some_and(|parent| available(parent, &mut destination_checks))
                && item.torrent.as_ref().is_none_or(|torrent| {
                    shut.allows(&torrent.folder)
                        && (torrent.folder == original
                            || original.parent() == Some(torrent.folder.as_path()))
                })
                && !occupied_by_other_file(&item);
            if !safe || taken.contains(&path_key(&item.dest)) {
                if !*fallback_safe
                    .get_or_insert_with(|| shut.allows(&fallback) && shut.safe_parent(&fallback))
                {
                    return Err(invalid(
                        "Choose a safe local General folder in Options → Save to before restoring this list.",
                    ));
                }
                let name = original
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&item.file_name);
                let base = fallback.join(sdl_engine::naming::sanitize(name));
                let key = path_key(&base);
                let mut candidate = base.clone();
                let mut n = suffixes.get(&key).copied().unwrap_or(0_u64);
                if n != 0 {
                    candidate = numbered(&base, n, &fallback);
                }
                while taken.contains(&path_key(&candidate)) || has_files(&candidate) {
                    cancelled(cancel)?;
                    n = n.checked_add(1).ok_or_else(ids_exhausted)?;
                    candidate = numbered(&base, n, &fallback);
                }
                suffixes.insert(key, n);
                item.backup_origin.get_or_insert(original.clone());
                item.dest = candidate;
                item.scan_result = None;
                if item.status != Status::Complete {
                    item.downloaded = 0;
                }
                plan.relocated += 1;
            }
            item.file_name = item
                .dest
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("download")
                .to_owned();
            // A backup cannot authorize automatic removal on the restoring machine.
            if let Some(torrent) = &mut item.torrent {
                torrent.owned.clear();
                if let Some(share) = &mut torrent.share {
                    share.then = crate::torrents::ShareEnd::Stop;
                }
            }
            if let Some(torrent) = &mut item.torrent
                && item.dest != original
            {
                torrent.folder = if torrent.folder == original {
                    item.dest.clone()
                } else {
                    item.dest.parent().unwrap_or(downloads).to_owned()
                };
            }
            if let Some(remote) = &mut item.remote {
                remote.folder = item.dest.clone();
            }
            plan.history_only += usize::from(item.backup_history_only);
            let id = plan.next_id;
            plan.next_id = plan.next_id.checked_add(1).ok_or_else(ids_exhausted)?;
            remap.insert(item.id, id);
            item.id = id;
            taken.insert(path_key(&item.dest));
            plan.items.push(item);
        }

        let mut queue_names: HashMap<_, _> = plan
            .queues
            .iter()
            .enumerate()
            .map(|(index, q)| (name_key(&q.name), index))
            .collect();
        for mut queue in self.queues {
            cancelled(cancel)?;
            let mut members = HashSet::new();
            queue.items = queue
                .items
                .into_iter()
                .filter_map(|id| remap.get(&id).copied())
                .filter(|id| members.insert(*id))
                .collect();
            let key = name_key(&queue.name);
            if let Some(&index) = queue_names.get(&key) {
                if can_append(&plan.queues[index], &queue) {
                    plan.queues[index].items.extend(queue.items);
                    continue;
                }
                if queue.items.is_empty() {
                    continue;
                }
                // Keep the restored members together without feeding a running or scheduled queue.
                let mut suffix = 1_u64;
                loop {
                    let name = format!("{} (restored {suffix})", queue.name);
                    let Some(&index) = queue_names.get(&name_key(&name)) else {
                        queue.name = name;
                        break;
                    };
                    if can_append(&plan.queues[index], &queue) {
                        plan.queues[index]
                            .items
                            .extend(std::mem::take(&mut queue.items));
                        break;
                    }
                    suffix = suffix.checked_add(1).ok_or_else(ids_exhausted)?;
                }
                if queue.items.is_empty() {
                    continue;
                }
            }
            queue.running = false;
            queue.creator_downloads = false;
            queue.files_at_once = queue.files_at_once.max(1);
            switch_off(&mut queue.schedule);
            queue_names.insert(name_key(&queue.name), plan.queues.len());
            plan.queues.push(queue);
        }
        Ok(plan)
    }
}

fn ids_exhausted() -> io::Error {
    invalid("There are no free download list identifiers.")
}

fn can_append(local: &Queue, incoming: &Queue) -> bool {
    let s = &local.schedule;
    local.sync == incoming.sync
        && !local.running
        && !local.creator_downloads
        && !s.start_on_startup
        && s.start_at.is_none()
        && s.once.is_none()
        && s.open_when_done.is_none()
        && !s.hang_up
        && !s.exit_when_done
        && s.turn_off.is_none()
}

// Adapted from MDM: importing must never start downloads or run completion actions.
fn switch_off(schedule: &mut Schedule) {
    schedule.start_on_startup = false;
    schedule.start_at = None;
    schedule.once = None;
    schedule.wake = false;
    schedule.open_when_done = None;
    schedule.hang_up = false;
    schedule.exit_when_done = false;
    schedule.turn_off = None;
    schedule.force_close = false;
    schedule.stop_at = schedule
        .stop_at
        .filter(|&(h, m, s)| h < 24 && m < 60 && s < 60);
}

fn occupied_by_other_file(item: &Item) -> bool {
    match item.dest.symlink_metadata() {
        Ok(meta) => {
            return is_link(&meta)
                || item.status != Status::Complete
                || if meta.is_file() {
                    item.size.is_some_and(|size| size != meta.len())
                } else {
                    !meta.is_dir()
                        || (item.gallery.is_none()
                            && item.zip_pick.is_none()
                            && item.torrent.is_none()
                            && item.remote.is_none())
                };
        }
        Err(error) if error.kind() != io::ErrorKind::NotFound => return true,
        Err(_) => {}
    }
    if item.status == Status::Complete {
        return false;
    }
    // Loading an unfinished row can migrate legacy sidecars. Keep those files untouched
    // when restoring a backup because the legacy sidecars have no verified ownership here.
    if legacy_sidecars(&item.dest)
        .iter()
        .any(|path| exists_or_inaccessible(path))
    {
        return true;
    }
    if !has_files(&item.dest) {
        return false;
    }
    let state = sdl_engine::state::state_path(&item.dest);
    let part = sdl_engine::naming::part_path(&item.dest);
    // Existing sidecars can be reused only for the same ordinary download and original path.
    // The transfer engine still validates their segments and remote representation on resume.
    item.video.is_some()
        || item.gallery.is_some()
        || item.zip_pick.is_some()
        || item.torrent.is_some()
        || item.remote.is_some()
        || item.backup_history_only
        || ![&state, &part].into_iter().all(|file| {
            file.symlink_metadata()
                .is_ok_and(|m| m.is_file() && !is_link(&m))
        })
        || !sdl_engine::state::ResumeState::load(&state)
            .is_ok_and(|saved| saved.url == item.url && saved.dest == item.dest)
}

fn exists_or_inaccessible(path: &Path) -> bool {
    !matches!(path.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound)
}

fn legacy_sidecars(path: &Path) -> [PathBuf; 2] {
    [".idmnext.json", ".idmnext.part"].map(|suffix| {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        PathBuf::from(name)
    })
}

pub(crate) fn has_files(path: &Path) -> bool {
    [
        path.to_owned(),
        sdl_engine::state::state_path(path),
        sdl_engine::naming::part_path(path),
    ]
    .into_iter()
    .chain(legacy_sidecars(path))
    .any(|path| exists_or_inaccessible(&path))
}

fn numbered(base: &Path, n: u64, directory: &Path) -> PathBuf {
    let stem = base
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("download");
    let ext = base.extension().and_then(|s| s.to_str());
    let tail = ext.map_or_else(|| format!(" ({n})"), |ext| format!(" ({n}).{ext}"));
    // Leave room for the suffix even when the original name was already at the name limit.
    let mut end = stem.len().min(160_usize.saturating_sub(tail.len()));
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    directory.join(format!("{}{tail}", &stem[..end]))
}

pub(crate) fn is_link(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        // FILE_ATTRIBUTE_REPARSE_POINT includes directory junctions.
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    metadata.file_type().is_symlink()
}

// Adapted from MDM's Shut. Reject system and startup folders, hidden home entries, UNC,
// device/stream paths, short-name aliases, and symlinks or junctions in the directory chain.
struct Shut {
    folders: Vec<PathBuf>,
    home: Option<PathBuf>,
}

impl Shut {
    fn now() -> Self {
        let env = |key| std::env::var_os(key).map(PathBuf::from);
        let home = dirs::home_dir();
        let mut folders: Vec<PathBuf> = sdl_ipc::data_dir().into_iter().collect();
        if cfg!(windows) {
            folders.extend(
                [
                    "SystemRoot",
                    "windir",
                    "ProgramFiles",
                    "ProgramFiles(x86)",
                    "ProgramW6432",
                    "ProgramData",
                    "APPDATA",
                    "LOCALAPPDATA",
                ]
                .into_iter()
                .filter_map(env),
            );
            folders.extend(
                [
                    r"C:\Windows",
                    r"C:\Program Files",
                    r"C:\Program Files (x86)",
                    r"C:\ProgramData",
                ]
                .into_iter()
                .map(PathBuf::from),
            );
        } else {
            folders.extend(
                [
                    "/bin",
                    "/boot",
                    "/dev",
                    "/etc",
                    "/private/etc",
                    "/var/spool",
                    "/lib",
                    "/lib32",
                    "/lib64",
                    "/proc",
                    "/sbin",
                    "/sys",
                    "/usr",
                    "/System",
                    "/Library",
                    "/Applications",
                ]
                .into_iter()
                .map(PathBuf::from),
            );
            folders.extend(env("XDG_CONFIG_HOME"));
            folders.extend(home.as_ref().map(|h| h.join("Library")));
        }
        Self { folders, home }
    }

    fn allows(&self, place: &Path) -> bool {
        if !place.is_absolute() || place.file_name().is_none() {
            return false;
        }
        for component in place.components() {
            match component {
                Component::Prefix(prefix)
                    if !matches!(prefix.kind(), std::path::Prefix::Disk(_)) =>
                {
                    return false;
                }
                Component::ParentDir | Component::CurDir => return false,
                Component::Normal(name) => {
                    let Some(name) = name.to_str() else {
                        return false;
                    };
                    if sdl_engine::naming::sanitize(name) != name
                        || (cfg!(windows)
                            && name
                                .split('~')
                                .skip(1)
                                .any(|tail| tail.starts_with(|c: char| c.is_ascii_digit())))
                    {
                        return false;
                    }
                }
                _ => {}
            }
        }
        let place = path_key(place);
        let below = |dir: &Path| {
            let dir = path_key(dir);
            place
                .strip_prefix(&dir)
                .filter(|tail| tail.is_empty() || tail.starts_with('/'))
        };
        !self.folders.iter().any(|dir| below(dir).is_some())
            && !self
                .home
                .as_deref()
                .and_then(below)
                .is_some_and(|tail| tail.starts_with("/."))
    }

    fn safe_parent(&self, directory: &Path) -> bool {
        directory
            .ancestors()
            .all(|path| match path.symlink_metadata() {
                Ok(metadata) => metadata.is_dir() && !is_link(&metadata),
                Err(error) => error.kind() == io::ErrorKind::NotFound,
            })
    }

    fn existing_local_dir(&self, directory: &Path) -> bool {
        self.allows(directory) && self.safe_parent(directory) && directory.is_dir()
    }
}

pub enum Event {
    Exported(usize),
    Loaded(Backup),
    Planned { plan: Plan, local: Local },
}

pub struct Work {
    cancel: CancellationToken,
    result: mpsc::Receiver<io::Result<Event>>,
}

impl Work {
    pub fn export(
        ctx: &egui::Context,
        path: PathBuf,
        bytes: Vec<u8>,
        count: usize,
    ) -> io::Result<Self> {
        Self::start(ctx, move |cancel| {
            save(&path, &bytes, cancel).map(|()| Event::Exported(count))
        })
    }

    pub fn import(ctx: &egui::Context, path: PathBuf) -> io::Result<Self> {
        Self::start(ctx, move |cancel| load(&path, cancel).map(Event::Loaded))
    }

    pub fn plan(ctx: &egui::Context, backup: Backup, local: Local) -> io::Result<Self> {
        Self::start(ctx, move |cancel| {
            let plan = backup.plan(&local, cancel)?;
            cancelled(cancel)?;
            Ok(Event::Planned { plan, local })
        })
    }

    fn start(
        ctx: &egui::Context,
        run: impl FnOnce(&CancellationToken) -> io::Result<Event> + Send + 'static,
    ) -> io::Result<Self> {
        let (send, result) = mpsc::channel();
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("download list backup".into())
            .spawn(move || {
                let _ = send.send(run(&token));
                ctx.request_repaint();
            })?;
        Ok(Self { cancel, result })
    }

    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    pub fn poll(&self) -> Option<io::Result<Event>> {
        match self.result.try_recv() {
            Ok(Ok(Event::Loaded(_) | Event::Planned { .. })) if self.cancel.is_cancelled() => {
                Some(Err(io::Error::other("Download list operation cancelled.")))
            }
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(io::Error::other(
                "Download list operation stopped unexpectedly.",
            ))),
        }
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{list::ListState, settings::Settings, statistics::Statistics};

    fn sandbox() -> tempfile::TempDir {
        // Windows rejects AppData as a restore destination. Keep fixtures in the build
        // directory, outside the source directories scanned by the help tests.
        let target = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap()
            .join("target");
        std::fs::create_dir_all(&target).unwrap();
        tempfile::tempdir_in(target).unwrap()
    }

    fn row(id: u64, dest: &Path, status: Status) -> Item {
        let mut item = Item::new(
            id,
            format!("https://example.test/{id}").parse().unwrap(),
            dest.to_owned(),
            Category::General,
        );
        item.status = status;
        item
    }

    fn category(id: u32, name: &str) -> CustomCategory {
        CustomCategory {
            id,
            name: name.into(),
            types: "ZIP".into(),
            folder: None,
        }
    }

    fn roundtrip(dir: &Path, rows: &[Item], queues: &[Queue], cats: &[CustomCategory]) -> Backup {
        let (bytes, _) = snapshot(rows, queues, cats).unwrap();
        let path = dir.join(FILE_NAME);
        let token = CancellationToken::new();
        save(&path, &bytes, &token).unwrap();
        load(&path, &token).unwrap()
    }

    #[test]
    fn share_removal_consent_does_not_transfer_with_a_backup() {
        use crate::torrents::{ShareEnd, share_end};
        let dir = sandbox();
        let dir = dir.path();
        let mut item = row(21, &dir.join("payload"), Status::Stopped);
        item.torrent = Some(
            serde_json::from_value(serde_json::json!({
                "hash":"0123456789012345678901234567890123456789",
                "folder":dir, "files":null,
                "share":{"minutes":10, "then":"RemoveWithFiles"}
            }))
            .unwrap(),
        );
        let backup = roundtrip(dir, &[item], &[], &[]);
        let local = Local::snapshot(&[], &[], &[], 22, dir);
        let plan = backup.plan(&local, &CancellationToken::new()).unwrap();
        let spec = plan.items[0].torrent.as_ref().unwrap();
        assert_eq!(share_end(spec), ShareEnd::Stop);
        assert_eq!(spec.share.unwrap().minutes, Some(10));
    }

    #[test]
    fn real_round_trip_keeps_files_and_merges_by_identity() {
        let dir = sandbox();
        let dir = dir.path();
        let completed = dir.join("finished.zip");
        std::fs::write(&completed, b"original payload").unwrap();
        let mut done = row(20, &completed, Status::Complete);
        done.size = Some(16);
        done.downloaded = 16;
        done.description = "archive history".into();
        done.category = Category::Custom(2);
        let mut running = row(23, &dir.join("running.bin"), Status::Downloading);
        running.package = Some(crate::model::PackageTag {
            id: 3,
            name: "group".into(),
            extract: true,
            delete_after: true,
            ..Default::default()
        });
        let duplicates = row(24, &dir.join("existing.bin"), Status::Queued);
        let local_item = row(41, &duplicates.dest, Status::Error);
        let mut local_item = local_item;
        local_item.url = duplicates.url.clone();

        let mut incoming = Queue::new("Nightly", false);
        incoming.items = vec![23, 24, 20, 23];
        incoming.files_at_once = 7;
        incoming.speed_limit_kib = Some(42);
        incoming.schedule.start_at = Some((1, 2, 3));
        incoming.schedule.open_when_done = Some("program.exe".into());
        incoming.schedule.retries = Some(3);
        let mut local_queue = Queue::new("nightly", false);
        local_queue.items = vec![41];
        local_queue.running = true;
        let source_cats = [category(2, "Archives"), category(1, "Research")];
        let local_cats = [category(2, "Pictures"), category(7, " ARCHIVES ")];
        let backup = roundtrip(dir, &[done, running, duplicates], &[incoming], &source_cats);
        let local = Local::snapshot(&[local_item], &[local_queue.clone()], &local_cats, 52, dir);
        let plan = backup.plan(&local, &CancellationToken::new()).unwrap();
        assert_eq!(plan.duplicates, 1);
        assert_eq!(plan.relocated, 0);
        assert_eq!(plan.items.len(), 2);
        assert_eq!(plan.items[0].dest, completed);
        assert_eq!(plan.items[0].status, Status::Complete);
        assert_eq!(plan.items[0].downloaded, 16);
        assert_eq!(plan.items[0].description, "archive history");
        assert_eq!(plan.items[0].category, Category::Custom(7));
        assert_eq!(plan.items[1].status, Status::Stopped);
        let package = plan.items[1].package.as_ref().unwrap();
        assert!(!package.extract && !package.delete_after);
        assert_eq!(plan.queues[0], local_queue);
        let queue = &plan.queues[1];
        assert_eq!(queue.items, [53, 52]);
        assert_eq!(queue.files_at_once, 7);
        assert_eq!(queue.speed_limit_kib, Some(42));
        assert_eq!(queue.schedule.retries, Some(3));
        assert!(
            !queue.running
                && queue.schedule.start_at.is_none()
                && queue.schedule.open_when_done.is_none()
        );
        assert_eq!(plan.categories.len(), 3);
        assert_eq!(plan.next_id, 54);
        assert_eq!(std::fs::read(completed).unwrap(), b"original payload");

        let list = dir.join("downloads.json");
        let settings = Settings {
            custom_categories: plan.categories.clone(),
            ..Default::default()
        };
        crate::store::save_to(
            &list,
            plan.next_id,
            &plan.items,
            &ListState::default().layout(),
            &settings,
            &plan.queues,
            &Statistics::default(),
        )
        .unwrap();
        let disk: serde_json::Value =
            serde_json::from_slice(&std::fs::read(list).unwrap()).unwrap();
        assert_eq!(disk["next_id"], 54);
        assert_eq!(disk["items"][0]["id"], 52);
        assert_eq!(disk["items"][1]["status"], "Stopped");
        assert_eq!(disk["queues"][1]["items"], serde_json::json!([53, 52]));
    }

    #[test]
    fn relocation_is_safe_and_retry_is_idempotent() {
        let root = sandbox();
        let dir = root.path();
        let mut source = vec![
            row(1, Path::new("../protected.zip"), Status::Queued),
            row(2, &dir.join("absent").join("protected.zip"), Status::Queued),
            row(3, &dir.join("present.bin"), Status::Stopped),
        ];
        source[1].url = source[0].url.clone();
        source[2].downloaded = 8;
        let existing = dir.join("present.bin");
        std::fs::write(&existing, b"local user file").unwrap();
        let fallback = dir.join("Restored downloads");
        std::fs::create_dir(&fallback).unwrap();
        let reserved = fallback.join("protected.zip");
        std::fs::write(&reserved, b"also local").unwrap();
        roundtrip(dir, &source, &[], &[]);
        let token = CancellationToken::new();
        let read = || load(&dir.join(FILE_NAME), &token).unwrap();
        let plan = read()
            .plan(&Local::snapshot(&[], &[], &[], 10, dir), &token)
            .unwrap();
        assert_eq!(plan.relocated, 3);
        assert_eq!(plan.items[0].dest, fallback.join("protected (1).zip"));
        assert_eq!(plan.items[1].dest, fallback.join("protected (2).zip"));
        assert_eq!(plan.items[2].downloaded, 0);
        assert_eq!(std::fs::read(existing).unwrap(), b"local user file");
        assert_eq!(std::fs::read(reserved).unwrap(), b"also local");
        let settings = Settings::default();
        let list = dir.join("downloads.json");
        crate::store::save_to(
            &list,
            plan.next_id,
            &plan.items,
            &ListState::default().layout(),
            &settings,
            &plan.queues,
            &Statistics::default(),
        )
        .unwrap();
        let persisted: serde_json::Value =
            serde_json::from_slice(&std::fs::read(list).unwrap()).unwrap();
        let reloaded: Vec<Item> = serde_json::from_value(persisted["items"].clone()).unwrap();
        let retry = read()
            .plan(
                &Local::snapshot(&reloaded, &plan.queues, &plan.categories, plan.next_id, dir),
                &token,
            )
            .unwrap();
        assert_eq!(retry.duplicates, 3);
        assert!(retry.items.is_empty());
        assert_eq!(retry.next_id, plan.next_id);
    }

    #[test]
    fn private_and_machine_local_state_stays_out() {
        let root = sandbox();
        let dir = root.path();
        let mut item = row(1, &dir.join("public.bin"), Status::Queued);
        item.url = "https://embedded-user:embedded-pass@example.test/data"
            .parse()
            .unwrap();
        item.login = Some(("runtime-user".into(), "runtime-password".into()));
        let mut private = row(2, &dir.join("private-name.bin"), Status::Complete);
        private.context.private = true;
        let mut remote = row(3, &dir.join("remote"), Status::Stopped);
        remote.remote = Some(crate::model::RemoteSpec {
            account: 42,
            transfer: Some("remote-transfer".into()),
            folder: dir.into(),
        });
        let mut queue = Queue::new("Mixed", false);
        queue.items = vec![1, 2, 3];
        let backup = roundtrip(dir, &[item, private, remote], &[queue], &[]);
        let file = std::fs::read_to_string(dir.join(FILE_NAME)).unwrap();
        for secret in [
            "private-name",
            "embedded-user",
            "embedded-pass",
            "runtime-user",
            "runtime-password",
            "remote-transfer",
        ] {
            assert!(!file.contains(secret));
        }
        assert_eq!(backup.count(), 2);
        assert_eq!(backup.queues[0].items, [1, 3]);
        let plan = backup
            .plan(
                &Local::snapshot(&[], &[], &[], 10, dir),
                &CancellationToken::new(),
            )
            .unwrap();
        assert_eq!(plan.history_only, 1);
        assert!(plan.items[1].backup_history_only);
        assert_eq!(plan.items[1].remote.as_ref().unwrap().account, 0);
        assert_eq!(plan.items[1].remote.as_ref().unwrap().transfer, None);
    }

    #[test]
    fn malformed_oversized_or_interrupted_files_leave_existing_backup_intact() {
        let root = sandbox();
        let dir = root.path();
        let existing = dir.join(FILE_NAME);
        let token = CancellationToken::new();
        save(&existing, b"original backup", &token).unwrap();
        assert!(save(&existing, b"replacement", &token).is_err());
        assert_eq!(std::fs::read(&existing).unwrap(), b"original backup");
        for data in [
            r#"{"swoopdl_download_list":1,"items":[],"queues":[],"categories":["#,
            r#"{"swoopdl_download_list":2,"items":[],"queues":[],"categories":[]}"#,
            r#"{"items":[],"queues":[],"categories":[]}"#,
            r#"{"swoopdl_download_list":1,"items":[],"queues":[],"categories":[]}junk"#,
        ] {
            let bad = dir.join("bad.json");
            std::fs::write(&bad, data).unwrap();
            assert!(load(&bad, &token).is_err());
        }
        let big = dir.join("large.json");
        // Seek past the read cap; writing one byte is sufficient to exercise the oversize check.
        use std::io::{Seek as _, SeekFrom};
        let mut file = std::fs::File::create(&big).unwrap();
        file.seek(SeekFrom::Start(MAX_BYTES as u64)).unwrap();
        file.write_all(b"x").unwrap();
        drop(file);
        assert_eq!(
            load(&big, &token).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );

        let output = dir.join("cancelled.json");
        let count_before = dir.read_dir().unwrap().count();
        let chunks: [&[u8]; 2] = [b"first chunk", b"second chunk"];
        let stopping = chunks.into_iter().enumerate().map(|(index, bytes)| {
            if index == 1 {
                token.cancel();
            }
            bytes
        });
        assert!(save_chunks(&output, stopping, &token).is_err());
        assert_eq!(dir.read_dir().unwrap().count(), count_before);
        assert!(save(&output, b"new backup", &token).is_err());
        assert!(!output.exists());
        assert!(load(&existing, &token).is_err());

        let (valid, _) = snapshot(&[], &[], &[]).unwrap();
        save(&output, &valid, &CancellationToken::new()).unwrap();
        assert_eq!(load(&output, &CancellationToken::new()).unwrap().count(), 0);
    }

    #[test]
    fn restore_reuses_matching_local_checkpoint_and_protects_foreign_partial() {
        use sdl_engine::state::{ResumeState, state_path};

        let root = sandbox();
        let dir = root.path();
        let dest = dir.join("resume.bin");
        let url = "https://example.test/1".parse::<url::Url>().unwrap();
        let part = sdl_engine::naming::part_path(&dest);
        std::fs::write(&part, b"partial").unwrap();
        ResumeState::new(url.clone(), url, dest.clone(), 7, Default::default())
            .write(&state_path(&dest))
            .unwrap();

        let mut matching = row(1, &dest, Status::Stopped);
        matching.downloaded = 3;
        let foreign = row(2, &dest, Status::Stopped);
        let legacy_dest = dir.join("old.bin");
        let [old_state, old_part] = legacy_sidecars(&legacy_dest);
        std::fs::write(&old_state, b"legacy state").unwrap();
        std::fs::write(&old_part, b"legacy payload").unwrap();
        let legacy = row(3, &legacy_dest, Status::Stopped);
        let backup = roundtrip(dir, &[matching, foreign, legacy], &[], &[]);
        let local = Local::snapshot(&[], &[], &[], 5, dir);
        let token = CancellationToken::new();
        let plan = backup.plan(&local, &token).unwrap();
        assert_eq!(plan.items[0].dest, dest);
        assert_eq!(plan.items[0].downloaded, 3);
        assert_eq!(
            plan.items[1].dest,
            dir.join("Restored downloads").join("resume.bin")
        );
        assert_eq!(
            plan.items[2].dest,
            dir.join("Restored downloads").join("old.bin")
        );
        assert_eq!(std::fs::read(part).unwrap(), b"partial");
        assert_eq!(std::fs::read(old_state).unwrap(), b"legacy state");
        assert_eq!(std::fs::read(old_part).unwrap(), b"legacy payload");
    }

    #[test]
    fn invalid_restore_plan_does_not_touch_download_files_or_list() {
        let root = sandbox();
        let dir = root.path();
        let path = dir.join("existing.bin");
        std::fs::write(&path, b"keep files").unwrap();
        let list = dir.join("downloads.json");
        std::fs::write(&list, b"keep list").unwrap();
        let backup = roundtrip(dir, &[row(1, &path, Status::Queued)], &[], &[]);
        let local = Local::snapshot(&[], &[], &[], u64::MAX, dir);
        assert!(backup.plan(&local, &CancellationToken::new()).is_err());
        assert_eq!(std::fs::read(list).unwrap(), b"keep list");
        assert_eq!(std::fs::read(path).unwrap(), b"keep files");
    }

    #[test]
    fn backup_with_one_hundred_thousand_entries() {
        let root = sandbox();
        let dir = root.path();
        let rows: Vec<_> = (1..=100_000)
            .map(|id| row(id, &dir.join(format!("{id}.bin")), Status::Complete))
            .collect();
        let backup = roundtrip(dir, &rows, &[], &[]);
        assert_eq!(backup.count(), rows.len());
        let token = CancellationToken::new();
        let local = Local::snapshot(&rows, &[], &[], 100_001, dir);
        let plan = backup.plan(&local, &token).unwrap();
        assert_eq!(plan.duplicates, rows.len());
        assert!(plan.items.is_empty());
    }
}
