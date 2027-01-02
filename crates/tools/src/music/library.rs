use anyhow::{Result, ensure};
use lofty::prelude::*;
use sdl_music::{Options, catalog};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

pub(super) fn marker(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".skip");
    name.into()
}

pub(super) fn scan(root: &Path, opts: &Options) -> Result<HashMap<String, PathBuf>> {
    let mut index = HashMap::new();
    if !opts.scan_for_songs {
        return Ok(index);
    }
    let root = root.canonicalize()?;
    let mut dirs = vec![root.clone()];
    let mut visited = std::collections::HashSet::new();
    while let Some(dir) = dirs.pop() {
        if !visited.insert(dir.canonicalize()?) {
            continue;
        }
        for file in fs::read_dir(dir)? {
            let file = file?;
            let path = file.path();
            let kind = file.file_type()?;
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                if path.canonicalize()?.starts_with(&root) {
                    dirs.push(path)
                }
                continue;
            }
            if !kind.is_file() {
                continue;
            }
            let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                continue;
            };
            if !ext.eq_ignore_ascii_case(&opts.format)
                && !opts
                    .detect_formats
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(ext))
            {
                continue;
            }
            if let Ok(url) = tagged_url(&path) {
                let old = index.entry(url).or_insert_with(|| path.clone());
                if path < *old {
                    *old = path
                }
            }
        }
    }
    Ok(index)
}

pub(super) fn detect(
    path: &Path,
    opts: &Options,
    scanned: Option<&PathBuf>,
) -> Result<Option<PathBuf>> {
    if path.try_exists()? {
        return Ok(None);
    }
    for ext in &opts.detect_formats {
        ensure!(super::codec(ext).is_ok(), "Unsupported detection format");
        let other = path.with_extension(ext);
        if other.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Ok(Some(other));
        }
    }
    Ok(scanned.cloned())
}

fn tagged_url(path: &Path) -> Result<String> {
    let audio = lofty::read_from_path(path)?;
    let value = audio
        .tags()
        .iter()
        .flat_map(|tag| tag.items())
        .filter_map(|item| item.value().text().or_else(|| item.value().locator()))
        .find(|v| catalog::track_id(v).is_ok())
        .ok_or_else(|| anyhow::anyhow!("Missing Spotify track URL in audio tags"))?;
    Ok(value.to_owned())
}

/// Import track identifiers only. Embedded media URLs never become download instructions.
pub fn tagged_urls(path: &Path) -> Result<Vec<String>> {
    if path.symlink_metadata()?.is_file() {
        return Ok(vec![tagged_url(path)?]);
    }
    ensure!(
        path.symlink_metadata()?.is_dir(),
        "Select a regular audio file or directory"
    );
    let opts = Options {
        scan_for_songs: true,
        detect_formats: ["flac", "wav", "ogg", "opus", "m4a"]
            .map(str::to_owned)
            .into(),
        ..Default::default()
    };
    let mut files: Vec<_> = scan(path, &opts)?.into_iter().collect();
    ensure!(!files.is_empty(), "No Spotify-tagged audio found");
    files.sort_by(|a, b| a.1.cmp(&b.1));
    Ok(files.into_iter().map(|(url, _)| url).collect())
}
