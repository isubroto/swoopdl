//! Downgrade recovery adapted from Mister Download Manager store.rs (#3043, GPL-3.0-or-later).
use super::{ListFile, parse_bytes};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

const OURS: &str = env!("CARGO_PKG_VERSION");
static HELD: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Default::default);
static RESTORED: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Default::default);

fn newest_path(p: &Path) -> PathBuf {
    p.with_extension("json.newest.bak")
}

// Read the writer even when the rest of a future schema is incompatible.
fn saved_by_of(bytes: &[u8]) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Only {
        saved_by: String,
    }
    serde_json::from_slice::<Only>(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))
        .ok()
        .map(|o| o.saved_by)
}

// Our encoder writes saved_by first. Avoid reading a second multi-megabyte
// list on normal startup. Fall back to JSON parsing for other layouts.
fn snapshot_writer(path: &Path) -> std::io::Result<Option<String>> {
    use std::io::Read;
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut header = [0; 128];
    let n = file.read(&mut header)?;
    if let Some(rest) = header[..n].strip_prefix(b"{\n  \"saved_by\": \"")
        && let Some(end) = rest.iter().position(|b| *b == b'"')
        && let Ok(version) = std::str::from_utf8(&rest[..end])
    {
        return Ok(Some(version.to_owned()));
    }
    Ok(saved_by_of(&std::fs::read(path)?))
}

fn recent_aside(p: &Path, since: u64) -> Option<ListFile> {
    let prefix = format!("{}.corrupt-", p.file_name()?.to_str()?);
    let now = std::time::UNIX_EPOCH.elapsed().ok()?.as_secs();
    let mut candidates = std::fs::read_dir(p.parent()?)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let stamp = entry
                .file_name()
                .to_str()?
                .strip_prefix(&prefix)?
                .strip_suffix(".bak")?
                .parse::<u64>()
                .ok()?;
            (stamp >= since && stamp <= now && now - stamp <= 30 * 86400)
                .then(|| (stamp, entry.path()))
        })
        .collect::<Vec<_>>();
    candidates.sort_unstable();
    candidates
        .into_iter()
        .rev()
        .find_map(|(_, path)| super::parse(&path))
}

pub(super) fn restore(p: &Path, list: ListFile, floor: u64) -> (ListFile, usize) {
    let newest = newest_path(p);
    let writer = match snapshot_writer(&newest) {
        Ok(writer) => writer,
        Err(_) => {
            HELD.lock().unwrap().insert(p.to_owned());
            return (list, 0);
        }
    };
    if writer
        .as_deref()
        .is_some_and(|v| crate::help::newer(v, OURS))
    {
        HELD.lock().unwrap().insert(p.to_owned());
        return (list, 0);
    }
    HELD.lock().unwrap().remove(p);
    if list
        .saved_by
        .as_deref()
        .is_some_and(|v| !crate::help::newer(writer.as_deref().unwrap_or(OURS), v))
    {
        return (list, 0);
    }
    let bytes = std::fs::read(&newest).ok();
    let since = newest
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    let aside = recent_aside(p, since);
    let legacy = bytes.is_none();
    let Some(copy) = aside.or_else(|| bytes.as_deref().and_then(parse_bytes)) else {
        return (list, 0);
    };
    // A readable list keeps its monotonic counter through deletions. A reset
    // reuses ids, even if new downloads have already overtaken the old counter.
    if legacy && copy.saved_by.is_some() {
        return (list, 0);
    }
    if list.next_id >= copy.next_id && !list.items.iter().any(|i| i.id < copy.next_id) {
        return (list, 0);
    }
    let (back, count) = merge(list, copy, floor, legacy);
    if count > 0 {
        RESTORED.lock().unwrap().insert(p.to_owned());
    }
    (back, count)
}

fn merge(mut older: ListFile, mut copy: ListFile, floor: u64, legacy: bool) -> (ListFile, usize) {
    let ids: HashMap<_, _> = copy
        .items
        .iter()
        .map(|i| (i.id, (&i.url, &i.dest)))
        .collect();
    // A reused id signals a reset even when some rows still match, e.g.
    // after a crash between writing the merged snapshot and the main list.
    let reused = older.items.iter().any(|i| {
        ids.get(&i.id)
            .is_some_and(|pair| *pair != (&i.url, &i.dest))
    });
    let shared = older.items.iter().any(|i| ids.contains_key(&i.id));
    let threshold = if shared && !reused { older.next_id } else { 0 };
    let existing: HashSet<_> = older.items.iter().map(|i| (&i.url, &i.dest)).collect();
    let mut restored = HashSet::new();
    copy.items.retain(|i| {
        i.id >= threshold
            && !existing.contains(&(&i.url, &i.dest))
            && !i.context.private
            && i.site.is_none()
            && restored.insert(i.id)
    });
    let count = copy.items.len();
    if count == 0 {
        return (older, 0);
    }
    let mut next = floor.max(older.next_id).max(copy.next_id).max(1).max(
        older
            .items
            .iter()
            .chain(&copy.items)
            .map(|i| i.id.saturating_add(1))
            .max()
            .unwrap_or(1),
    );
    let mut remap = HashMap::new();
    for i in &older.items {
        if restored.contains(&i.id) {
            remap.insert(i.id, next);
            let Some(n) = next.checked_add(1) else {
                return (older, 0);
            };
            next = n;
        }
    }
    for i in &mut older.items {
        if let Some(id) = remap.get(&i.id) {
            i.id = *id;
        }
    }
    for q in &mut older.queues {
        for id in &mut q.items {
            if let Some(new) = remap.get(id) {
                *id = *new;
            }
        }
    }
    for mut q in copy.queues {
        q.items.retain(|id| restored.contains(id));
        if let Some(target) = older.queues.iter_mut().find(|other| other.name == q.name) {
            target.items.extend(q.items);
        } else if !q.items.is_empty() {
            older.queues.push(q);
        }
    }
    if !legacy {
        older.settings = copy.settings;
        older.columns = copy.columns;
        older.statistics = copy.statistics;
    }
    copy.items.append(&mut older.items);
    older.items = copy.items;
    older.next_id = next;
    (older, count)
}

pub(super) fn before_save(p: &Path, json: &[u8]) -> std::io::Result<()> {
    if RESTORED.lock().unwrap().contains(p) {
        sdl_ipc::private_write(&p.with_extension("json.older.bak"), &std::fs::read(p)?)?;
        RESTORED.lock().unwrap().remove(p);
    }
    if !HELD.lock().unwrap().contains(p) {
        sdl_ipc::private_write(&newest_path(p), json)?;
    }
    Ok(())
}
