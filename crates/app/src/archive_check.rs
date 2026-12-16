//! Desktop queue for completed archive checks and ZIP repair.

use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use sdl_extract::check::{Damage, Test, Verdict};
use sdl_extract::volumes::set_key;
use tokio::runtime::Handle;
use tokio::sync::oneshot;

use crate::model::{Item, Status};

pub const AUTO_LIMIT: u64 = 4 << 30;

pub fn eligible(item: &Item) -> bool {
    let name = item.file_name.to_ascii_lowercase();
    item.status == Status::Complete
        && item.live.is_none()
        && item.scan_pending.is_none()
        && item.torrent.is_none()
        && item.video.is_none()
        && item.gallery.is_none()
        && item.site.is_none()
        && (set_key(&name).is_some() || name.ends_with(".7z"))
}

pub fn group(item: &Item, items: &[Item]) -> Vec<u64> {
    let Some(key) = set_key(&item.file_name) else {
        return vec![item.id];
    };
    items
        .iter()
        .filter(|other| {
            other.id == item.id
                || (other.dest.parent() == item.dest.parent()
                    && set_key(&other.file_name).as_ref() == Some(&key))
        })
        .map(|other| other.id)
        .collect()
}

pub struct Prompt {
    pub id: u64,
    pub path: PathBuf,
    pub modified: SystemTime,
    pub damage: Damage,
    pub dialog: crate::dialogs::Confirm,
}

pub struct Job {
    pub id: u64,
    pub ids: Vec<u64>,
    pub path: PathBuf,
    pub automatic: bool,
    pub repair: Option<Repair>,
}

pub struct Repair {
    pub damage: Damage,
    pub modified: SystemTime,
    pub source: sdl_engine::repair::Source,
    pub request: crate::app::RequestParts,
    pub scanner: PathBuf,
}

pub enum ResultInfo {
    Tested(Verdict, SystemTime),
    Repaired(u64),
    Skipped(sdl_extract::Error),
    Failed(io::Error),
}

struct Running {
    job: Job,
    result: oneshot::Receiver<ResultInfo>,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
pub struct Checks {
    queue: VecDeque<Job>,
    running: Option<Running>,
}

impl Checks {
    pub fn push(&mut self, job: Job) {
        self.queue.push_back(job);
    }

    pub fn repairing(&self, id: u64) -> bool {
        self.running
            .as_ref()
            .is_some_and(|run| run.job.id == id && run.job.repair.is_some())
            || self
                .queue
                .iter()
                .any(|job| job.id == id && job.repair.is_some())
    }

    pub fn poll(&mut self, rt: &Handle, ctx: &egui::Context) -> Option<(Job, ResultInfo)> {
        if let Some(run) = &mut self.running {
            use oneshot::error::TryRecvError;
            let result = match run.result.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Closed) => {
                    ResultInfo::Failed(io::Error::other("Archive worker stopped."))
                }
            };
            return Some((self.running.take().expect("running").job, result));
        }
        let job = self.queue.pop_front()?;
        let (send, result) = oneshot::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let path = job.path.clone();
        let repair = job.repair.as_ref().map(|r| {
            (
                r.damage.clone(),
                r.modified,
                r.source.clone(),
                (r.request.headers.clone(), r.request.opts.clone()),
                r.scanner.clone(),
            )
        });
        let repaint = ctx.clone();
        rt.spawn_blocking(move || {
            let tool = crate::extractq::seven_zip();
            let how = Test {
                tool: tool.as_deref(),
                cancel: Some(&flag),
                progress: None,
            };
            let result = if let Some((damage, modified, source, request, scanner)) = repair {
                match sdl_extract::repair::zip(
                    &path,
                    modified,
                    &damage,
                    &source,
                    request,
                    &how,
                    |staged| {
                        if scanner.as_os_str().is_empty()
                            || crate::scanner::scan_files(&scanner, &[staged.to_owned()], || {
                                flag.load(Ordering::Relaxed)
                            }) == crate::scanner::ScanResult::Clean
                        {
                            Ok(())
                        } else {
                            Err(io::Error::other(
                                "The repaired ZIP did not pass the malware scan.",
                            ))
                        }
                    },
                ) {
                    Ok(bytes) => ResultInfo::Repaired(bytes),
                    Err(error) => ResultInfo::Failed(error),
                }
            } else {
                verify(&path, &how)
            };
            let _ = send.send(result);
            repaint.request_repaint();
        });
        self.running = Some(Running {
            job,
            result,
            cancel,
        });
        None
    }
}

impl Drop for Checks {
    fn drop(&mut self) {
        if let Some(run) = &self.running {
            run.cancel.store(true, Ordering::Relaxed);
        }
    }
}

fn verify(path: &Path, how: &Test<'_>) -> ResultInfo {
    let modified = || path.metadata()?.modified();
    let checked = (|| {
        let before = modified()?;
        let verdict = sdl_extract::check::test(path, how);
        if modified()? != before {
            return Err(io::Error::other("The archive changed during verification."));
        }
        Ok(match verdict {
            Ok(verdict) => ResultInfo::Tested(verdict, before),
            Err(error) => ResultInfo::Skipped(error),
        })
    })();
    checked.unwrap_or_else(ResultInfo::Failed)
}
