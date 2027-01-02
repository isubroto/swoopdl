// Swoopdl, modified 2026-12-23. Subtitle-only downloads adapted from MDM (GPL-3.0-or-later).
use super::*;

// Keep partial and converted files away from existing user files. Only publish
// finished tracks, even when yt-dlp exits successfully after a warning.
fn tracks(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_file()
            && path
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.starts_with("track."))
            && path
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|s| SUB_EXTS.contains(&s))
            && entry.metadata()?.len() > 0
        {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

fn publish(files: Vec<PathBuf>, dir: &Path, stem: &str, p: &mut Progress) -> Result<(), String> {
    let mut pending = Vec::new();
    let mut saved = Vec::new();
    let mut bytes = 0u64;
    for file in files {
        let suffix = file
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|s| s.strip_prefix("track."))
            .ok_or("Invalid subtitle name")?;
        let dest = dir.join(format!("{stem}.{suffix}"));
        let size = file.metadata().map_err(|e| e.to_string())?.len();
        if dest.try_exists().map_err(|e| e.to_string())? {
            return Err(format!("Subtitle file already exists: {}", dest.display()));
        }
        pending.push((file, dest, size));
    }
    for (file, dest, size) in pending {
        // Same filesystem. Atomic create, no overwrite and no file-sized buffer.
        std::fs::hard_link(&file, &dest)
            .map_err(|e| format!("Cannot save {}: {e}", dest.display()))?;
        bytes = bytes.saturating_add(size);
        saved.push(dest);
    }
    let mut saved = saved.into_iter();
    p.state = State::Done(saved.next().ok_or("No subtitles were saved")?);
    p.side_files = saved.collect();
    p.downloaded = bytes;
    p.total = Some(bytes);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn save(
    exe: &Path,
    url: &str,
    dir: &Path,
    stem: &str,
    browser: &[String],
    args: &[String],
    progress: &Mutex<Progress>,
    child: &Child,
) {
    let result = (|| -> Result<(), String> {
        let stopped = || progress.lock().unwrap().state == State::Stopped;
        let (info, _) = look_up_cancellable(exe, url, browser, None, stopped)?;
        let stage = tempfile::tempdir_in(dir).map_err(|e| e.to_string())?;
        let file = stage.path().join("info.json");
        std::fs::write(&file, info.to_string()).map_err(|e| e.to_string())?;
        let mut ours = args.to_vec();
        let template = stage.path().join("track");
        ours.extend([
            "-o".into(),
            format!("{}.%(ext)s", template_text(&template.to_string_lossy())),
        ]);
        for pass in 0..2 {
            let Some(ran) = run(exe, &ours, &file, progress, child, None)? else {
                return Ok(());
            };
            end(child);
            let refused = subtitle_failures(&ran.warnings);
            let files = tracks(stage.path()).map_err(|e| e.to_string())?;
            let success = ran.status.is_ok_and(|s| s.success());
            if success && refused.is_empty() && !files.is_empty() {
                let mut p = progress.lock().unwrap();
                if p.state == State::Running {
                    publish(files, dir, stem, &mut p)?;
                    // Clean up before releasing the lock that makes Done visible.
                    drop(stage);
                }
                return Ok(());
            }
            if pass == 1 {
                return Err(if success || ran.failure.is_empty() {
                    "Could not save the requested subtitles".into()
                } else {
                    ran.failure
                });
            }
            note(progress, "Retrying subtitle download".into());
            if !pause(subs_retry_delay(), progress) {
                return Ok(());
            }
        }
        Ok(())
    })();
    end(child);
    if let Err(error) = result {
        let mut p = progress.lock().unwrap();
        if p.state == State::Running {
            p.state = State::Failed(error);
        }
    }
}
