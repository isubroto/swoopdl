use crate::{Event, Options, Track, m3u, query, spotify::official};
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
    let path = query::resource(input)?;
    notify(Event::Started);
    let result = official::fetch(&path, options.skip_explicit).await;
    notify(match &result {
        Ok(rows) => Event::Loaded(rows.len()),
        Err(_) => Event::Failed,
    });
    result
}
/// Publish only complete exports. Refuse collisions even if another writer wins the race.
pub fn save(path: &Path, tracks: &[Track]) -> Result<()> {
    ensure!(!tracks.is_empty(), "No tracks selected");
    publish(path, |file| {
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
    use std::io::Write;
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
    {
        let mut out = std::io::BufWriter::new(&mut file);
        write(&mut out)?;
        out.flush()?;
    }
    file.as_file().sync_all()?;
    file.persist_noclobber(path)?;
    Ok(())
}
