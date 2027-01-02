//! The MCP server end to end: the real program over stdio, as an assistant starts it, against a
//! stand-in for the app that listens and answers as the app's channel does (sdl_ipc).

// Swoopdl, modified 2026-12-23. Adapted from MDM (GPL-3.0-or-later).
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

/// The app's stand-in: `ipc.json` in `dir`, one answer per connection, every request kept.
fn fake_app(dir: &std::path::Path, api_on: bool) -> Arc<Mutex<Vec<Value>>> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::fs::write(
        dir.join("ipc.json"),
        json!({ "port": port, "token": "secret" }).to_string(),
    )
    .unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let mut interrupted = false;
    std::thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            let mut line = String::new();
            BufReader::new(&conn).read_line(&mut line).unwrap();
            let req: Value = serde_json::from_str(&line).unwrap();
            let answer = if req["token"] != "secret" {
                "denied".to_owned()
            } else if !api_on && (req["query"].is_string() || req["action"].is_string()) {
                json!({ "error": "the automation API is off", "code": "api-off" }).to_string()
            } else if req["video_page_answer"] == true {
                match req["video_page"].as_str() {
                    Some("https://example.org/headless") => {
                        json!({"error":"No window"}).to_string()
                    }
                    Some("https://example.org/interrupted") if !interrupted => {
                        interrupted = true;
                        continue;
                    }
                    Some("https://example.org/legacy") => "ok".to_owned(),
                    _ => "video-opened".to_owned(),
                }
            } else if req["query"] == "list" {
                json!({ "downloads": [
                    { "id": 1, "file": "old.zip", "url": "https://example.com/old.zip", "status": "Complete", "path": "/downloads/f", "size": 100, "downloaded": 50, "speed": 0, "added": null },
                    { "id": 2, "file": "new.iso", "url": "https://example.com/new.iso", "status": "Downloading", "path": "/downloads/f", "size": 100, "downloaded": 50, "speed": 0, "added": null },
                ], "speed": 1000 })
                .to_string()
            } else if req["action"].is_string() {
                json!({ "done": req["ids"], "skipped": [] }).to_string()
            } else {
                "ok".to_owned()
            };
            log.lock().unwrap().push(req);
            (&conn).write_all(format!("{answer}\n").as_bytes()).unwrap();
        }
    });
    seen
}

struct Mcp {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next: u64,
}

impl Mcp {
    fn start(data: &std::path::Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_swoopdl-mcp"))
            .env("SDL_DATA_DIR", data)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut mcp = Self {
            child,
            input,
            output,
            next: 1,
        };
        let init = mcp.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "1" },
            }),
        );
        assert_eq!(init["serverInfo"]["name"], "swoopdl");
        assert!(init["instructions"].as_str().unwrap().contains("api on"));
        mcp.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
        mcp
    }

    fn send(&mut self, msg: Value) {
        writeln!(self.input, "{msg}").unwrap();
        self.input.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        loop {
            let mut line = String::new();
            assert!(
                self.output.read_line(&mut line).unwrap() > 0,
                "server closed"
            );
            let msg: Value = serde_json::from_str(&line).unwrap();
            if msg["id"] == id {
                assert!(msg["error"].is_null(), "{msg}");
                return msg["result"].clone();
            }
        }
    }

    /// A tool's text and whether it is an error.
    fn call(&mut self, tool: &str, args: Value) -> (String, bool) {
        let r = self.request("tools/call", json!({ "name": tool, "arguments": args }));
        let text = r["content"][0]["text"].as_str().unwrap().to_owned();
        (text, r["isError"] == true)
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn an_assistant_lists_adds_and_acts_through_the_app() {
    let data = tempfile::tempdir().unwrap();
    let seen = fake_app(data.path(), true);
    let mut mcp = Mcp::start(data.path());

    let tools = mcp.request("tools/list", json!({}));
    let mut names: Vec<&str> = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "add_download",
            "download_video",
            "list_downloads",
            "pause_downloads",
            "remove_downloads",
            "resume_downloads",
            "spotify_cancel",
            "spotify_download",
            "spotify_progress",
            "spotify_search",
            "spotify_settings",
            "spotify_tracks",
            "start_queue"
        ]
    );

    let (list, err) = mcp.call("list_downloads", json!({ "status": "downloading" }));
    assert!(!err, "{list}");
    let list: Value = serde_json::from_str(&list).unwrap();
    assert_eq!(list["downloads"][0]["id"], 2);
    assert_eq!(list["matching"], 1);

    let (text, err) = mcp.call(
        "add_download",
        json!({ "url": "https://example.com/a.zip", "folder": "D:\\Files", "later": true }),
    );
    assert!(!err && text.contains("main queue"), "{text}");
    let (text, err) = mcp.call("add_download", json!({ "url": "file:///etc/passwd" }));
    assert!(err && text.contains("isn't an address"), "{text}");

    let (text, err) = mcp.call(
        "remove_downloads",
        json!({ "ids": [1], "delete_files": true }),
    );
    assert!(!err && text.contains(r#""done":[1]"#), "{text}");
    let (_, err) = mcp.call("pause_downloads", json!({ "ids": [2] }));
    assert!(!err);
    let (_, err) = mcp.call("start_queue", json!({}));
    assert!(!err);

    for url in ["ftp://example.com/v", "file:///tmp/a", "https://", ""] {
        let (text, err) = mcp.call("download_video", json!({"url":url}));
        assert!(err && text.contains("HTTP"), "{text}");
    }
    let page = "https://example.org/course?lesson=2#part";
    let (text, err) = mcp.call("download_video", json!({"url":format!(" {page} ")}));
    assert!(!err && text.contains("Download video window"), "{text}");

    // What reached the app: the fields its channel reads (sdl_ipc::Command), with the token.
    let seen = seen.lock().unwrap();
    let mut videos = seen.iter().filter(|r| r["video_page"].is_string());
    let video = videos.next().unwrap();
    assert_eq!(video["video_page"], page);
    assert_eq!(video["video_page_answer"], true);
    assert!(video["url"].is_null());
    assert!(videos.next().is_none());
    let add = seen.iter().find(|r| r["url"].is_string()).unwrap();
    assert_eq!(add["url"], "https://example.com/a.zip");
    assert_eq!(add["dir"], "D:\\Files");
    assert_eq!(
        (add["later"].clone(), add["silent"].clone()),
        (json!(true), json!(true))
    );
    assert!(
        seen.iter()
            .any(|r| r["action"] == "delete" && r["ids"] == json!([1]))
    );
    assert!(
        seen.iter()
            .any(|r| r["action"] == "pause" && r["ids"] == json!([2]))
    );
    assert!(seen.iter().any(|r| r["start_queue"] == true));
    assert!(seen.iter().all(|r| r["token"] == "secret"));
}

#[test]
fn spotify_download_sends_only_validated_job_options() {
    let data = tempfile::tempdir().unwrap();
    let seen = fake_app(data.path(), true);
    let mut mcp = Mcp::start(data.path());
    let (_, err) = mcp.call("spotify_download", json!({"url":"library.spotdl"}));
    assert!(err);
    let url = "https://open.spotify.com/track/1234567890123456789012";
    let (_, err) = mcp.call(
        "spotify_download",
        json!({"url":url,"providers":["--exec"]}),
    );
    assert!(err);
    let _ = mcp.call("spotify_download", json!({"url":url}));
    let seen = seen.lock().unwrap();
    let jobs: Vec<_> = seen
        .iter()
        .filter_map(|r| r["query"].as_str()?.strip_prefix("music:"))
        .collect();
    assert_eq!(jobs.len(), 1);
    let request: Value = serde_json::from_str(jobs[0]).unwrap();
    assert_eq!(
        request,
        json!(["",{"operation":"download","url":url,"format":"mp3","bitrate":"128k","providers":["youtube-music"],"skip_explicit":false}])
    );
}

#[test]
fn says_when_the_api_is_off_or_the_app_is_not_running() {
    let data = tempfile::tempdir().unwrap();
    fake_app(data.path(), false);
    let mut mcp = Mcp::start(data.path());
    let (text, err) = mcp.call("list_downloads", json!({}));
    assert!(err && text.contains("api on"), "{text}");

    let (text, err) = mcp.call(
        "download_video",
        json!({"url":"https://example.org/headless"}),
    );
    assert!(err && text.contains("No window"), "{text}");
    let (text, err) = mcp.call(
        "download_video",
        json!({"url":"https://example.org/legacy"}),
    );
    assert!(err && text.contains("did not confirm"), "{text}");

    let args = json!({"url":"https://example.org/interrupted"});
    let (_, err) = mcp.call("download_video", args.clone());
    assert!(err);
    let (text, err) = mcp.call("download_video", args);
    assert!(!err && text.contains("Download video window"), "{text}");

    let empty = tempfile::tempdir().unwrap();
    let mut mcp = Mcp::start(empty.path());
    let (text, err) = mcp.call(
        "download_video",
        json!({"url":"https://example.org/lesson"}),
    );
    assert!(err && text.contains("isn't running"), "{text}");
    let (text, err) = mcp.call("pause_downloads", json!({ "ids": [1] }));
    assert!(err && text.contains("isn't running"), "{text}");
}
