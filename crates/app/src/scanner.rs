//! Optional malware scanning of files saved by the desktop download list.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

const FILE_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScanResult {
    Clean,
    Detected,
    Failed,
    Interrupted,
}

impl ScanResult {
    fn from_exit(code: Option<i32>) -> Self {
        match code {
            Some(0) => Self::Clean,
            Some(1) => Self::Detected,
            _ => Self::Failed,
        }
    }

    pub fn text(self) -> &'static str {
        match self {
            Self::Clean => crate::i18n::t("Malware scan: no threats reported"),
            Self::Detected => crate::i18n::t("Malware scan: threat detected"),
            Self::Failed => crate::i18n::t("Malware scan failed"),
            Self::Interrupted => crate::i18n::t("Malware scan interrupted"),
        }
    }
}

pub fn valid_program(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    #[cfg(windows)]
    return path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        && path
            .file_stem()
            .is_some_and(|stem| !stem.eq_ignore_ascii_case("cmd"));
    #[cfg(not(windows))]
    true
}

pub type Pending = oneshot::Receiver<ScanResult>;

struct Job {
    program: PathBuf,
    files: Vec<PathBuf>,
    done: oneshot::Sender<ScanResult>,
    repaint: egui::Context,
}

/// A single worker scans files in order so a batch doesn't spawn a scanner per download at once.
#[derive(Default)]
pub struct Scanner {
    jobs: Option<mpsc::Sender<Job>>,
}

impl Scanner {
    pub fn start(
        &mut self,
        program: PathBuf,
        files: Vec<PathBuf>,
        repaint: &egui::Context,
    ) -> Option<Pending> {
        if self.jobs.is_none() {
            let (send, jobs) = mpsc::channel::<Job>();
            std::thread::Builder::new()
                .name("download-scanner".into())
                .spawn(move || {
                    for job in jobs {
                        if !job.done.is_closed() {
                            let result =
                                scan_files(&job.program, &job.files, || job.done.is_closed());
                            let _ = job.done.send(result);
                            job.repaint.request_repaint();
                        }
                    }
                })
                .ok()?;
            self.jobs = Some(send);
        }
        let (done, pending) = oneshot::channel();
        self.jobs
            .as_ref()?
            .send(Job {
                program,
                files,
                done,
                repaint: repaint.clone(),
            })
            .ok()?;
        Some(pending)
    }
}

pub(crate) fn scan_files(
    program: &Path,
    files: &[PathBuf],
    cancelled: impl Fn() -> bool,
) -> ScanResult {
    if files.is_empty() || !valid_program(program) || !program.is_file() {
        return ScanResult::Failed;
    }
    let mut result = ScanResult::Clean;
    for file in files {
        if cancelled() {
            return ScanResult::Interrupted;
        }
        match (result, scan_file(program, file)) {
            (_, ScanResult::Detected) => result = ScanResult::Detected,
            (ScanResult::Clean, ScanResult::Failed) => result = ScanResult::Failed,
            _ => (),
        }
    }
    result
}

fn scan_file(program: &Path, file: &Path) -> ScanResult {
    let Ok(file) = std::path::absolute(file) else {
        return ScanResult::Failed;
    };
    if !file.is_file() {
        return ScanResult::Failed;
    }
    let mut command = Command::new(program);
    command
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            tracing::warn!("could not start the download scanner: {error}");
            return ScanResult::Failed;
        }
    };
    let status = crate::launch::wait_within(&mut child, FILE_TIMEOUT);
    ScanResult::from_exit(status.and_then(|status| status.code()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_a_detection_from_a_scanner_failure() {
        assert_eq!(ScanResult::from_exit(Some(0)), ScanResult::Clean);
        assert_eq!(ScanResult::from_exit(Some(1)), ScanResult::Detected);
        assert_eq!(ScanResult::from_exit(Some(2)), ScanResult::Failed);
        assert_eq!(ScanResult::from_exit(None), ScanResult::Failed);
    }

    #[test]
    fn reports_a_missing_scanner_through_the_worker() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("saved & file.txt");
        std::fs::write(&file, "download").unwrap();
        let pending = Scanner::default()
            .start(
                dir.path().join("missing.exe"),
                vec![file],
                &egui::Context::default(),
            )
            .unwrap();
        assert_eq!(pending.blocking_recv().unwrap(), ScanResult::Failed);
    }
}
