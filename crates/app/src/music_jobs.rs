use sdl_music::controls::{FORMATS, RATES, Request};
use sdl_tools::music::{Job, Provider, Source};
use serde_json::{Value, json};
use std::{collections::HashMap, path::Path};
use tokio::{runtime::Handle, sync::watch, task::JoinHandle};

#[derive(Default, serde::Serialize)]
struct Progress {
    state: &'static str,
    total: usize,
    completed: usize,
    skipped: usize,
    failed: Vec<usize>,
}
struct Session {
    progress: watch::Receiver<Progress>,
    task: JoinHandle<()>,
    cancelled: bool,
}
impl Drop for Session {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Session {
    fn status(&self) -> Value {
        let progress = self.progress.borrow();
        let mut v = json!(*progress);
        if self.cancelled {
            v["state"] = json!("cancelled");
        } else if self.task.is_finished() && matches!(progress.state, "loading" | "running") {
            v["state"] = json!("failed");
        }
        v
    }
}
#[derive(Default)]
pub struct Jobs(HashMap<String, Session>);
impl Jobs {
    pub fn handle(&mut self, payload: &str, remote: bool, rt: &Handle, downloads: &Path) -> Value {
        let Ok((device, req)) = serde_json::from_str::<(String, Request)>(payload) else {
            return json!({"error":"invalid music request"});
        };
        if req.validate().is_err() {
            return json!({"error":"invalid music options"});
        }
        let owner = if remote {
            format!("browser:{device}")
        } else {
            "automation".into()
        };
        let Request::Download {
            url,
            format,
            bitrate,
            providers,
            skip_explicit,
        } = req
        else {
            if matches!(req, Request::Settings {}) {
                return json!({"formats":FORMATS,"bitrates":RATES,"providers":sdl_music::providers::NAMES,"format":"mp3","bitrate":"128k","provider":"youtube-music"});
            }
            let Some(s) = self.0.get_mut(&owner) else {
                return json!({"state":"idle"});
            };
            if matches!(req, Request::Cancel {}) && !s.task.is_finished() {
                s.cancelled = true;
                s.task.abort();
            }
            return s.status();
        };
        if self.0.get(&owner).is_some_and(|s| !s.task.is_finished())
            || self.0.values().filter(|s| !s.task.is_finished()).count() >= 4
        {
            return json!({"error":"music busy","code":"busy"});
        }
        if self.0.len() >= 64 {
            self.0.retain(|_, s| !s.task.is_finished());
        }
        let directory = downloads.to_owned();
        let (tx, progress) = watch::channel(Progress {
            state: "loading",
            ..Default::default()
        });
        let task = rt.spawn(async move {
            let Some(tool) = sdl_tools::tools_dir().and_then(|d| sdl_tools::ffmpeg::installed(&d))
            else {
                tx.send_modify(|p| p.state = "missing-ffmpeg");
                return;
            };
            let Ok(mut tracks) = sdl_music::spotify::public_lookup(&url, skip_explicit).await
            else {
                tx.send_modify(|p| p.state = "lookup-failed");
                return;
            };
            if tracks.is_empty() || tracks.len() > 100 {
                tx.send_modify(|p| p.state = "invalid-track-count");
                return;
            }
            for track in &mut tracks {
                track.fields.remove("download_url");
            }
            tx.send_modify(|p| {
                p.total = tracks.len();
                p.state = "running";
            });
            let job = Job {
                source: Source::Provider(Provider {
                    audio: providers,
                    search_query: None,
                    only_verified_results: false,
                    options: Default::default(),
                    ffmpeg_args: String::new(),
                }),
                directory,
                opts: sdl_music::Options {
                    format,
                    bitrate,
                    ..Default::default()
                },
                metadata_only: false,
                cover: None,
                lyrics: None,
            };
            let result = job
                .run_with_progress(tool, tracks, Default::default(), |index, row| {
                    tx.send_modify(|p| {
                        p.completed += 1;
                        if row.skipped {
                            p.skipped += 1;
                        }
                        if row.error.is_some() {
                            p.failed.push(index + 1);
                        }
                    });
                })
                .await;
            tx.send_modify(|p| {
                p.state = if result.is_err() {
                    "failed"
                } else {
                    "complete"
                }
            });
        });
        let session = Session {
            task,
            progress,
            cancelled: false,
        };
        let answer = session.status();
        self.0.insert(owner, session);
        answer
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn browser_sessions_are_isolated_from_each_other_and_automation() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let mut jobs = Jobs::default();
        let (_tx, progress) = watch::channel(Progress {
            state: "running",
            completed: 1,
            total: 3,
            failed: vec![1],
            skipped: 0,
        });
        jobs.0.insert(
            "browser:first".into(),
            Session {
                task: rt.spawn(std::future::pending()),
                progress,
                cancelled: false,
            },
        );
        let mut request = |device: &str, remote: bool, req: Request| {
            let query = req.query(device).unwrap();
            jobs.handle(
                query.strip_prefix("music:").unwrap(),
                remote,
                rt.handle(),
                Path::new("."),
            )
        };
        assert_eq!(request("first", false, Request::Cancel {})["state"], "idle");
        assert_eq!(request("second", true, Request::Cancel {})["state"], "idle");
        let status = request("first", true, Request::Progress {});
        assert_eq!(status["state"], "running");
        assert_eq!(status["failed"], json!([1]));
        assert_eq!(
            request("first", true, Request::Cancel {})["state"],
            "cancelled"
        );
        assert_eq!(
            request("first", true, Request::Settings {})["formats"],
            json!(FORMATS)
        );
    }
}
