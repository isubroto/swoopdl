use crate::Song;
use crate::{Result, catalog::track_id};
use std::collections::HashSet;
use std::{
    fs::File,
    io::{BufRead, BufReader, Write},
    path::Path,
};

fn entries(file: &File) -> Result<HashSet<String>> {
    anyhow::ensure!(
        file.metadata()?.is_file(),
        "Expected a regular archive file"
    );
    let mut seen = HashSet::new();
    for line in BufReader::new(file).lines() {
        let line = line?;
        let url = line.trim();
        if !url.is_empty() {
            track_id(url)?;
            seen.insert(url.to_owned());
        }
    }
    Ok(seen)
}

/// Filter against previous runs only. Duplicate tracks in this batch retain their positions.
pub fn filter(path: &Path, songs: &mut Vec<Song>) -> Result<()> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    file.try_lock_shared()?;
    let seen = entries(&file)?;
    songs.retain(|s| !seen.contains(&s.url));
    Ok(())
}

/// Append only after export succeeds. Validate the existing archive before adding bytes.
pub fn record(path: &Path, songs: &[Song]) -> Result<()> {
    use std::io::{Read, Seek, SeekFrom};
    for song in songs {
        track_id(&song.url)?;
    }
    let mut file = File::options()
        .create(true)
        .read(true)
        .append(true)
        .open(path)?;
    file.try_lock()?;
    let mut seen = entries(&file)?;
    let mut added = Vec::new();
    if file.metadata()?.len() > 0 {
        file.seek(SeekFrom::End(-1))?;
        let mut last = [0];
        file.read_exact(&mut last)?;
        if last[0] != b'\n' {
            added.push(b'\n');
        }
    }
    for song in songs {
        if seen.insert(song.url.clone()) {
            writeln!(added, "{}", song.url)?;
        }
    }
    file.write_all(&added)?;
    file.sync_all()?;
    Ok(())
}

/// Index a previous export by canonical track URL.
pub fn urls(songs: &[Song]) -> HashSet<&str> {
    songs.iter().map(|song| song.url.as_str()).collect()
}
