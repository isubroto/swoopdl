use crate::{Song, metadata};
use std::io::{self, Write};

pub fn write(mut file: impl Write, tracks: &[Song]) -> io::Result<()> {
    writeln!(file, "#EXTM3U")?;
    for track in tracks {
        crate::catalog::track_id(&track.url)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let title = match track
            .fields
            .get("album_artist")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            Some(artist) => format!("{artist} - {}", track.name).replace(['\r', '\n'], " "),
            None => metadata::title(track),
        };
        let seconds = track
            .fields
            .get("duration")
            .and_then(|v| v.as_i64())
            .filter(|n| *n > 0)
            .unwrap_or(-1);
        writeln!(file, "#EXTINF:{seconds},{title}\n{}", track.url)?;
    }
    Ok(())
}

/// Save absolute local paths so the playlist can live outside the audio folder.
pub fn local(path: &std::path::Path, files: &[std::path::PathBuf]) -> crate::Result<()> {
    crate::pipeline::publish(path, |out| {
        writeln!(out, "#EXTM3U")?;
        for file in files {
            let full = std::path::absolute(file)?;
            let name = full
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("Playlist paths must be UTF-8"))?;
            anyhow::ensure!(!name.contains(['\r', '\n']), "Invalid playlist path");
            writeln!(out, "{name}")?;
        }
        Ok(())
    })
}
