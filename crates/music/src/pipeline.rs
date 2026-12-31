use crate::{Event, Options, Track, m3u, spotify};
use anyhow::{Result, ensure};
use std::path::Path;

pub async fn lookup(input: &str, skip_explicit: bool) -> Result<Vec<Track>> {
    lookup_with(
        input,
        &Options {
            skip_explicit,
            ..Default::default()
        },
        |_| {},
    )
    .await
}

pub async fn lookup_with(
    input: &str,
    options: &Options,
    mut notify: impl FnMut(Event),
) -> Result<Vec<Track>> {
    notify(Event::Started);
    let result = spotify::Access::default()
        .lookup(input, options.skip_explicit)
        .await;
    notify(match &result {
        Ok(rows) => Event::Loaded(rows.len()),
        Err(_) => Event::Failed,
    });
    result
}
/// Publish only complete exports. Refuse collisions even if another writer wins the race.
pub fn save(path: &Path, tracks: &[Track]) -> Result<()> {
    export(path, tracks, false)
}

/// Only use after the file picker confirmed replacement of an existing file.
pub fn replace_export(path: &Path, tracks: &[Track]) -> Result<()> {
    export(path, tracks, true)
}

fn export(path: &Path, tracks: &[Track], replace: bool) -> Result<()> {
    ensure!(!tracks.is_empty(), "No tracks selected");
    publish_with(path, replace, |file| {
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("m3u8") || ext.eq_ignore_ascii_case("m3u"))
        {
            m3u::write(file, tracks)?;
        } else if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("spotdl"))
        {
            crate::catalog::write_tracks(file, tracks)?;
        } else {
            serde_json::to_writer_pretty(file, tracks)?;
        }
        Ok(())
    })
}

pub(crate) fn publish(
    path: &Path,
    write: impl FnOnce(&mut dyn std::io::Write) -> Result<()>,
) -> Result<()> {
    publish_with(path, false, write)
}

fn publish_with(
    path: &Path,
    replace: bool,
    write: impl FnOnce(&mut dyn std::io::Write) -> Result<()>,
) -> Result<()> {
    use std::io::Write;
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
    {
        let mut out = std::io::BufWriter::new(&mut file);
        write(&mut out)?;
        out.flush()?;
    }
    file.as_file().sync_all()?;
    if replace {
        file.persist(path)?;
    } else {
        file.persist_noclobber(path)?;
    }
    Ok(())
}
