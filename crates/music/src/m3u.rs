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
