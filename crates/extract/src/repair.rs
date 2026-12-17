//! Replace a damaged ZIP only after the repaired copy passes archive verification.

use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::SystemTime;

use reqwest::header::HeaderMap;
use sdl_engine::{Options, repair::Source};
use tokio::runtime::Handle;

use crate::check::{Damage, Test, Verdict};

/// Run on a Tokio blocking thread. The original stays in place until the staged copy passes.
pub fn zip(
    archive: &Path,
    modified: SystemTime,
    damage: &Damage,
    source: &Source,
    request: (HeaderMap, Options),
    test: &Test<'_>,
    before_commit: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<u64> {
    let runtime = Handle::try_current().map_err(io::Error::other)?;
    let ranges = damage
        .ranges
        .as_deref()
        .filter(|r| !r.is_empty())
        .ok_or_else(|| io::Error::other("The damaged ZIP entries could not be located."))?;
    let _reservation = sdl_engine::naming::reserve(archive)
        .ok_or_else(|| io::Error::other("The ZIP is in use."))?;
    let unchanged = || {
        let meta = archive.symlink_metadata()?;
        if !meta.is_file() || meta.len() != source.size() || meta.modified()? != modified {
            return Err(io::Error::other("The ZIP changed after it was checked."));
        }
        Ok(())
    };
    let cancelled = || {
        if test.cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Archive repair cancelled.",
            ));
        }
        Ok(())
    };
    unchanged()?;
    cancelled()?;
    let parent = archive
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let temp = tempfile::Builder::new()
        .prefix(".sdl-zip-repair-")
        .tempdir_in(parent)?;
    let staged = temp.path().join("archive.zip");
    let (headers, options) = request;
    let original = std::fs::File::open(archive)?;
    let permissions = original.metadata()?.permissions();
    let mut original = original.take(source.size());
    let mut copy = std::fs::File::create_new(&staged)?;
    let mut buffer = vec![0; 1024 * 1024];
    loop {
        cancelled()?;
        let count = original.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        copy.write_all(&buffer[..count])?;
    }
    drop(copy);
    drop(original);
    unchanged()?;
    let mark = options.on_file_created.clone();
    let keep_time = options.server_time;
    runtime.block_on(async {
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .open(&staged)
            .await?;
        let fetch = source.fetch(&mut file, ranges, &headers, options);
        let watch = async {
            loop {
                cancelled()?;
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        };
        tokio::select! { result = fetch => result, result = watch => result }
    })?;
    cancelled()?;
    let scan = before_commit(&staged);
    cancelled()?;
    scan?;
    let verdict = crate::check::test(&staged, test);
    cancelled()?;
    match verdict.map_err(io::Error::other)? {
        Verdict::Whole => {}
        Verdict::Damaged(_) => {
            return Err(io::Error::other(
                "The ZIP is still damaged after refetching.",
            ));
        }
    }
    if let Some(hash) = &source.checksum
        && !sdl_engine::verify::matches_while(&staged, hash, cancelled)?
    {
        return Err(io::Error::other(
            "The repaired ZIP does not match the original checksum.",
        ));
    }
    if let Some(mark) = mark {
        (mark.0)(&staged);
    }
    let staged_file = std::fs::File::options().write(true).open(&staged)?;
    if keep_time {
        staged_file.set_times(std::fs::FileTimes::new().set_modified(modified))?;
    }
    staged_file.set_permissions(permissions)?;
    staged_file.sync_all()?;
    drop(staged_file);
    unchanged()?;
    cancelled()?;
    std::fs::rename(&staged, archive)?;
    Ok(ranges.iter().map(|(start, end)| end - start).sum())
}
