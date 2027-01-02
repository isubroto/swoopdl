//! Sync receipts stay in the app data directory. Imported catalogs never authorize file removal.
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sdl_music::{Song, catalog, spotify::Access, sync};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

#[derive(clap::Args, Default)]
pub(super) struct Changes {
    #[arg(long, requires = "directory")]
    ffmpeg: Option<PathBuf>,
    /// Remove unchanged files created by a previous sync in this directory.
    #[arg(long,requires_all=["previous","directory"],conflicts_with="sync_without_deleting")]
    sync_delete: bool,
    /// Rename owned files when titles or artists change.
    #[arg(long,requires_all=["previous","directory"],conflicts_with="sync_without_deleting")]
    sync_rename: bool,
    #[arg(long)]
    sync_without_deleting: bool,
    /// Also manage LRC files created by sync.
    #[arg(long,requires_all=["previous","directory"],conflicts_with="sync_without_deleting")]
    sync_remove_lrc: bool,
    #[command(flatten)]
    lyrics: super::LyricsArgs,
    #[command(flatten)]
    search: super::LibrarySearch,
    #[command(flatten)]
    transfer: super::TransferArgs,
    #[arg(long, requires = "directory", default_value="mp3", value_parser=["mp3","flac","ogg","opus","m4a","wav"])]
    format: String,
    #[arg(long, requires = "directory", default_value = "128k")]
    bitrate: String,
}

pub(super) struct Sync {
    pub url: String,
    pub skip_explicit: bool,
    pub output: PathBuf,
    pub previous: Option<PathBuf>,
    pub source: Option<PathBuf>,
    pub directory: Option<PathBuf>,
    pub changes: Changes,
}

#[derive(Serialize, Deserialize, Clone)]
struct Owned {
    url: String,
    file: String,
    digest: String,
}

fn digest(path: &Path) -> Result<String> {
    ensure!(
        path.symlink_metadata()?.is_file(),
        "Expected regular sync file"
    );
    let mut hash = Sha256::new();
    let mut file = fs::File::open(path)?;
    let mut block = [0u8; 32768];
    loop {
        let n = file.read(&mut block)?;
        if n == 0 {
            break;
        }
        hash.update(&block[..n]);
    }
    Ok(URL_SAFE_NO_PAD.encode(hash.finalize()))
}

fn child(root: &Path, file: &str) -> Result<PathBuf> {
    ensure!(
        !file.contains(['/', '\\', ':', '\0'])
            && !file.starts_with('.')
            && matches!(
                Path::new(file).extension().and_then(|s| s.to_str()),
                Some("mp3" | "flac" | "ogg" | "opus" | "m4a" | "wav" | "lrc")
            ),
        "Unsafe sync path"
    );
    let path = root.join(file);
    if let Ok(meta) = path.symlink_metadata() {
        ensure!(
            meta.is_file() && path.canonicalize()?.parent() == Some(root),
            "Unsafe sync file"
        );
    }
    Ok(path)
}

fn receipt(root: &Path, snapshot: &Path) -> Result<PathBuf> {
    let key = serde_json::to_vec(&(root, snapshot.canonicalize()?, digest(snapshot)?))?;
    let dir = sdl_ipc::data_dir()
        .context("Missing app data folder")?
        .join("music-sync");
    sdl_ipc::private_dir(&dir)?;
    Ok(dir.join(format!(
        "{}.json",
        URL_SAFE_NO_PAD.encode(Sha256::digest(key))
    )))
}

fn read_owned(root: &Path, previous: Option<&Path>) -> Result<Vec<Owned>> {
    let Some(previous) = previous else {
        return Ok(Vec::new());
    };
    let file = receipt(root, previous)?;
    if !file.try_exists()? {
        return Ok(Vec::new());
    }
    Ok(serde_json::from_slice(&fs::read(file)?)?)
}

#[derive(Default)]
struct Plan {
    keep: Vec<Owned>,
    moves: Vec<(PathBuf, PathBuf)>,
    remove: Vec<(PathBuf, String)>,
}

fn plan(root: &Path, owned: Vec<Owned>, tracks: &[Song], flags: &Changes) -> Result<Plan> {
    let mut plan = Plan::default();
    let mut targets = HashSet::new();
    for mut entry in owned {
        let path = child(root, &entry.file)?;
        if !path.try_exists()? {
            continue;
        }
        let lrc = entry.file.ends_with(".lrc");
        let current = tracks.iter().find(|s| s.url == entry.url);
        let manage = !flags.sync_without_deleting && (!lrc || flags.sync_remove_lrc);
        let mut renamed = false;
        let delete = manage && flags.sync_delete && current.is_none();
        if !delete && current.is_none() {
            continue;
        }
        if manage
            && flags.sync_rename
            && let Some(song) = current
        {
            let mut name = PathBuf::from(sdl_music::text::filename(song, &Default::default()));
            name.set_extension(path.extension().context("Missing sync extension")?);
            let name = name.to_str().context("Invalid sync name")?;
            if name != entry.file {
                let new = child(root, name)?;
                ensure!(
                    !new.try_exists()? && targets.insert(name.to_lowercase()),
                    "Sync target already exists"
                );
                renamed = true;
                plan.moves.push((path.clone(), new));
                entry.file = name.into();
            }
        }
        if delete || renamed {
            ensure!(
                digest(&path)? == entry.digest,
                "Refusing to change a modified file: {}",
                path.display()
            );
            plan.remove.push((path, entry.digest.clone()));
        }
        if !delete {
            plan.keep.push(entry)
        }
    }
    Ok(plan)
}

impl Plan {
    fn publish(&self, root: &Path, output: &Path, url: &str, tracks: &[Song]) -> Result<()> {
        // Link first, without overwriting. Originals remain until snapshot and receipt are durable.
        let mut linked = Vec::new();
        let result = (|| -> Result<()> {
            for (from, to) in &self.moves {
                fs::hard_link(from, to)?;
                linked.push(to);
            }
            catalog::snapshot(output, url, tracks)?;
            sdl_ipc::private_write(&receipt(root, output)?, &serde_json::to_vec(&self.keep)?)?;
            Ok(())
        })();
        if result.is_err() {
            for path in linked {
                let _ = fs::remove_file(path);
            }
            return result;
        }
        for (file, expected) in &self.remove {
            ensure!(
                digest(file)? == *expected,
                "Sync file changed during update"
            );
            fs::remove_file(file)?;
        }
        Ok(())
    }
}

impl Sync {
    pub async fn run(self, access: &Access, json: bool) -> Result<()> {
        ensure!(!self.output.try_exists()?, "Snapshot already exists");
        ensure!(
            !self.changes.sync_remove_lrc || self.changes.sync_rename || self.changes.sync_delete,
            "Select --sync-delete or --sync-rename with --sync-remove-lrc"
        );
        let old = self
            .previous
            .as_deref()
            .map(catalog::read)
            .transpose()?
            .unwrap_or_default();
        let tracks = access.load(&self.url, self.skip_explicit).await?;
        let additions = sync::additions(&old, &tracks);
        let added = additions.len();
        let removed: Vec<_> = sync::additions(&tracks, &old)
            .into_iter()
            .map(|s| &s.url)
            .collect();
        if let Some(dir) = self.directory {
            fs::create_dir_all(&dir)?;
            let root = dir.canonicalize()?;
            let owned = read_owned(&root, self.previous.as_deref())?;
            let mut plan = plan(&root, owned, &tracks, &self.changes)?;
            let opts = sdl_music::Options {
                format: self.changes.format,
                bitrate: self.changes.bitrate,
                filter_results: !self.changes.search.dont_filter_results,
                ..Default::default()
            };
            // An old filename can be reused by a different track. Never delete its
            // existing audio after an import silently skipped that destination.
            for addition in &additions {
                let name = sdl_music::text::filename(addition, &opts);
                for path in plan
                    .remove
                    .iter()
                    .map(|(path, _)| path)
                    .chain(plan.moves.iter().map(|(_, target)| target))
                {
                    ensure!(
                        !path
                            .file_name()
                            .is_some_and(|file| file.to_string_lossy().eq_ignore_ascii_case(&name)),
                        "A new track conflicts with a pending sync change"
                    );
                }
            }
            if added > 0 {
                let source = match self.source {
                    Some(dir) => {
                        ensure!(dir.is_dir(), "Expected a local audio directory");
                        super::AudioSource::Local(dir)
                    }
                    None => {
                        let mut provider = self.changes.search.provider();
                        provider.options = self.changes.transfer.into();
                        super::AudioSource::Provider(provider)
                    }
                };
                let (lyrics, settings) = self.changes.lyrics.resolve()?;
                let job = sdl_tools::music::Job {
                    source,
                    directory: root.clone(),
                    opts,
                    cover: None,
                    lyrics,
                    metadata_only: false,
                };
                let rows = super::music_config::render(
                    job,
                    additions.into_iter().cloned().collect(),
                    settings,
                    self.changes.ffmpeg.as_deref(),
                )
                .await?;
                for row in rows {
                    if let Some(error) = row.error {
                        anyhow::bail!("Snapshot not advanced: {error}")
                    }
                    if row.skipped {
                        continue;
                    }
                    for file in std::iter::once(row.path.clone())
                        .chain(row.lrc_written.then(|| row.path.with_extension("lrc")))
                    {
                        if !file.try_exists()? {
                            continue;
                        }
                        let name = file
                            .strip_prefix(&root)?
                            .to_str()
                            .context("Invalid sync file")?;
                        ensure!(child(&root, name)? == file, "Unsafe sync output");
                        plan.keep.push(Owned {
                            url: row.url.clone(),
                            file: name.into(),
                            digest: digest(&file)?,
                        });
                    }
                }
            }
            plan.publish(&root, &self.output, &self.url, &tracks)?;
        } else {
            catalog::snapshot(&self.output, &self.url, &tracks)?
        }
        if json {
            super::emit(
                json!({"saved":self.output,"tracks":tracks.len(),"added":added,"removed":removed}),
            );
        } else {
            println!(
                "Saved {} tracks to {} ({added} new, {} removed)",
                tracks.len(),
                self.output.display(),
                removed.len()
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn owned(root: &Path, name: &str) -> Owned {
        let path = root.join(name);
        fs::write(&path, "generated").unwrap();
        Owned {
            file: name.into(),
            url: "https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp".into(),
            digest: digest(&path).unwrap(),
        }
    }
    #[test]
    fn sync_refuses_outside_and_modified_files() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        for name in [
            "../outside.mp3",
            r"..\outside.mp3",
            "/tmp/outside.mp3",
            "C:outside.mp3",
            "a.mp3:stream",
            "a.json",
        ] {
            assert!(child(&root, name).is_err());
        }
        let mut item = owned(&root, "unchanged.mp3");
        let flags = Changes {
            sync_delete: true,
            ..Default::default()
        };
        fs::write(root.join(&item.file), "changed").unwrap();
        assert!(plan(&root, vec![item.clone()], &[], &flags).is_err());
        item.file = "../outside.mp3".into();
        assert!(plan(&root, vec![item], &[], &flags).is_err());
    }
    #[test]
    fn sync_without_deleting_and_remove_lrc() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        let files = vec![owned(&root, "a.mp3"), owned(&root, "a.lrc")];
        for (delete, lrc, n) in [(false, false, 0), (true, false, 1), (true, true, 2)] {
            let flags = Changes {
                sync_delete: delete,
                sync_without_deleting: !delete,
                sync_remove_lrc: lrc,
                ..Default::default()
            };
            let p = plan(&root, files.clone(), &[], &flags).unwrap();
            assert_eq!(p.remove.len(), n);
        }
    }
    #[test]
    fn rename_refuses_collision() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        let file = owned(&root, "a.mp3");
        let song: Song = serde_json::from_value(
            json!({"url":file.url,"name":"New","artists":["A"],"explicit":false}),
        )
        .unwrap();
        let flags = Changes {
            sync_rename: true,
            ..Default::default()
        };
        let p = plan(
            &root,
            vec![file.clone()],
            std::slice::from_ref(&song),
            &flags,
        )
        .unwrap();
        assert_eq!(p.moves[0].1, root.join("A - New.mp3"));
        fs::write(&p.moves[0].1, "other").unwrap();
        assert!(plan(&root, vec![file], &[song], &flags).is_err());
    }
}
