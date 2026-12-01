"""Compare yt-dlp and Swoopdl's segmented engine on local HTTP media.

Build the CLI first, then run:
  python tools/bench/video_segments.py --cli target/debug/swoopdl-cli
Uses FFmpeg, ffprobe, and yt-dlp from PATH by default.
"""

import argparse
import hashlib
import http.server
import json
import pathlib
import re
import shutil
import statistics
import sys
import subprocess
import tempfile
import threading
import time
import urllib.parse

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--cli", default="swoopdl-cli")
parser.add_argument("--yt-dlp", default="yt-dlp")
parser.add_argument("--ffmpeg", default="ffmpeg")
parser.add_argument("--ffprobe", default="ffprobe")
parser.add_argument("--repetitions", type=int, default=3)
parser.add_argument("--chapters-only", action="store_true")
args = parser.parse_args()
if args.repetitions < 1:
    parser.error("--repetitions must be positive")
ffmpeg_path = shutil.which(args.ffmpeg)
if ffmpeg_path is None:
    parser.error(f"FFmpeg executable not found: {args.ffmpeg}")
args.ffmpeg = str(pathlib.Path(ffmpeg_path).resolve())


def run(*command):
    result = subprocess.run(command, capture_output=True, text=True, timeout=90)
    if result.returncode:
        raise RuntimeError(f"{command[0]} exited {result.returncode}: {result.stderr[-2000:]}")
    return result.stdout


def stream_hash(path):
    return run(args.ffmpeg, "-v", "error", "-i", str(path), "-map", "0:v:0",
               "-map", "0:a:0", "-c", "copy", "-f", "streamhash", "-")


def segmented_tracks(base, folder, scenario, names):
    for name in names:
        run(args.cli, "get", "--direct", "-c", "8", "-o", str(folder / name),
            f"{base}/{name}?{scenario}")


def check_faults(base, folder, current_info, expected_streams):
    case = folder / "faults"
    case.mkdir()
    expired = subprocess.run([args.cli, "get", "--direct", "-c", "8", "-o",
                              str(case / "expired.mp4"), f"{base}/video.mp4?expired"],
                             capture_output=True, text=True, timeout=30)
    assert expired.returncode and not (case / "expired.mp4").exists()
    assert "403" in expired.stderr + expired.stdout
    output = case / "fallback.mp4"
    run(args.yt_dlp, "--ignore-config", "--load-info-json", str(current_info), "-f", "v+a",
        "--ffmpeg-location", args.ffmpeg, "--merge-output-format", "mp4", "-q", "-o", str(output))
    assert stream_hash(output) == expected_streams

    dest = case / "cancelled.mp4"
    with subprocess.Popen([args.cli, "get", "--direct", "-c", "8", "-o", str(dest),
                           f"{base}/video.mp4?cancel"], stdout=subprocess.DEVNULL,
                          stderr=subprocess.DEVNULL) as transfer:
        try:
            transfer.wait(timeout=1)
        except subprocess.TimeoutExpired:
            transfer.terminate()
            transfer.wait(timeout=10)
        else:
            raise AssertionError("cancellation fixture ended before cancellation")
    assert not dest.exists()
    print("Verified expired URL rejection, fresh yt-dlp fallback, and process cancellation", flush=True)


def check_chapters(folder, base):
    info = folder / "chapters.info.json"
    source = folder / "video.mp4"
    info.write_text(json.dumps({
        "_type": "video", "extractor": "youtube", "extractor_key": "Youtube",
        "id": "sdl-test123", "title": "Chapter fixture", "duration": 14,
        "url": f"{base}/{source.name}", "ext": "mp4", "format_id": "direct",
        "chapters": [{"start_time": 0, "end_time": 7, "title": "First"},
                     {"start_time": 7, "end_time": 14, "title": "Second"}],
        "subtitles": {"en": [{"url": f"{base}/fixture.vtt", "ext": "vtt"}]},
    }), encoding="utf-8")
    output = folder / "chapters.mp4"
    command = [args.yt_dlp, "--ignore-config", "--load-info-json", str(info),
               "--ffmpeg-location", args.ffmpeg, "--embed-chapters", "--write-subs",
               "--sub-langs", "en", "--embed-subs", "--ignore-errors", "-q", "-o", str(output)]
    failure = subprocess.run(command + ["--sponsorblock-mark", "sponsor", "--sponsorblock-api", base],
                             capture_output=True, text=True, timeout=90)
    if failure.returncode:
        assert "Unable to communicate with SponsorBlock API" in failure.stderr, failure.stderr
        run(*command)
    result = json.loads(run(args.ffprobe, "-v", "error", "-show_chapters", "-show_streams",
                            "-of", "json", str(output)))
    assert [chapter["tags"]["title"] for chapter in result["chapters"]] == ["First", "Second"]
    assert {"video", "subtitle"} <= {stream["codec_type"] for stream in result["streams"]}
    print("Verified yt-dlp chapter and subtitle output with SponsorBlock unavailable", flush=True)


with tempfile.TemporaryDirectory(prefix="sdl-media-") as folder:
    folder = pathlib.Path(folder)
    run(args.ffmpeg, "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=30",
        "-t", "14", "-c:v", "mpeg4", "-q:v", "3", str(folder / "video.mp4"))
    run(args.ffmpeg, "-v", "error", "-f", "lavfi", "-i", "sine=frequency=700",
        "-t", "14", "-c:a", "aac", "-b:a", "192k", str(folder / "audio.m4a"))
    assets = {p.name: p.read_bytes() for p in folder.iterdir()}
    print("fixture", {k: len(v) for k, v in assets.items()}, flush=True)

    class Fixture(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"
        def log_message(self, *args):
            pass
        def do_HEAD(self):
            self.send_asset(False)
        def do_GET(self):
            self.send_asset(True)
        def send_asset(self, body):
            path = urllib.parse.urlsplit(self.path)
            if path.path.startswith("/api/skipSegments/"):
                self.server.sponsor_requests += 1
                self.send_error(503)
                return
            data = assets.get(path.path.rsplit("/", 1)[-1])
            if data is None:
                self.send_error(404)
                return
            if path.query == "expired":
                self.send_error(403)
                return
            start, end = 0, len(data)
            match = re.fullmatch(r"bytes=(\d+)-(\d*)", self.headers.get("Range", ""))
            if match:
                start = int(match[1])
                end = min(end, int(match[2]) + 1) if match[2] else end
                if start >= end:
                    self.send_error(416)
                    return
            self.send_response(206 if match else 200)
            self.send_header("Accept-Ranges", "bytes")
            self.send_header("ETag", '"sdl-test-content"')
            self.send_header("Content-Length", str(end - start))
            self.send_header("Content-Type", "video/mp4" if path.path.endswith(".mp4") else "audio/mp4")
            if match:
                self.send_header("Content-Range", f"bytes {start}-{end-1}/{len(data)}")
            self.end_headers()
            if body:
                try:
                    for i in range(start, end, 32768):
                        chunk = data[i:min(i + 32768, end)]
                        self.wfile.write(chunk)
                        if path.query in ("throttle", "cancel"):
                            rate = 2 * 1024 * 1024 if path.query == "throttle" else 128 * 1024
                            time.sleep(len(chunk) / rate)
                except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
                    pass

    class LocalServer(http.server.ThreadingHTTPServer):
        def handle_error(self, request, client_address):
            if not isinstance(sys.exc_info()[1], ConnectionError):
                super().handle_error(request, client_address)

    server = LocalServer(("127.0.0.1", 0), Fixture)
    server.sponsor_requests = 0
    threading.Thread(target=server.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{server.server_port}"
    assets["fixture.vtt"] = b"WEBVTT\n\n00:00:00.000 --> 00:00:02.000\nHello\n"
    check_chapters(folder, base)
    assert server.sponsor_requests > 0
    del assets["fixture.vtt"]
    if args.chapters_only:
        server.shutdown()
        sys.exit(0)
    digests = {k: hashlib.sha256(v).digest() for k, v in assets.items()}
    reference = folder / "reference.mp4"
    def mux(video, audio, output):
        run(args.ffmpeg, "-v", "error", "-i", str(video), "-i", str(audio),
            "-map", "0:v:0", "-map", "1:a:0", "-c", "copy", str(output))

    mux(folder / "video.mp4", folder / "audio.m4a", reference)
    expected_streams = stream_hash(reference)
    results = {}
    for scenario in ("throttle", "unrestricted"):
        info = folder / f"{scenario}.info.json"
        info.write_text(json.dumps({
            "_type": "video",
            "extractor": "generic",
            "extractor_key": "Generic",
            "id": "swoopdl-benchmark",
            "title": "Local benchmark",
            "formats": [
                {"format_id": "v", "ext": "mp4", "vcodec": "mpeg4", "acodec": "none",
                 "url": f"{base}/video.mp4?{scenario}"},
                {"format_id": "a", "ext": "m4a", "vcodec": "none", "acodec": "aac",
                 "url": f"{base}/audio.m4a?{scenario}"},
            ],
        }), encoding="utf-8")
        for repeat in range(args.repetitions):
            modes = ("yt-dlp", "segmented") if repeat % 2 == 0 else ("segmented", "yt-dlp")
            for mode in modes:
                case = folder / f"{scenario}-{repeat}-{mode}"
                case.mkdir()
                output = case / "muxed.mp4"
                start = time.perf_counter()
                if mode == "yt-dlp":
                    run(args.yt_dlp, "--ignore-config", "--load-info-json", str(info), "-f", "v+a",
                        "--ffmpeg-location", args.ffmpeg, "--merge-output-format", "mp4",
                        "-q", "-o", str(output))
                else:
                    segmented_tracks(base, case, scenario, assets)
                    mux(case / "video.mp4", case / "audio.m4a", output)
                seconds = time.perf_counter() - start
                if mode == "segmented":
                    for name, digest in digests.items():
                        assert hashlib.sha256((case / name).read_bytes()).digest() == digest
                metadata = json.loads(run(args.ffprobe, "-v", "error", "-show_entries",
                                          "stream=codec_type", "-of", "json", str(output)))
                assert {stream["codec_type"] for stream in metadata["streams"]} == {"video", "audio"}
                assert stream_hash(output) == expected_streams, f"streams changed in {mode}"
                results.setdefault((scenario, mode), []).append(seconds)
                print(f"{scenario:12} {mode:10} {seconds:.3f}s", flush=True)
        baseline = statistics.median(results[scenario, "yt-dlp"])
        segmented = statistics.median(results[scenario, "segmented"])
        print(f"{scenario}: yt-dlp {baseline:.3f}s median, segmented {segmented:.3f}s median "
              f"({(1 - segmented / baseline):+.1%} elapsed time saved)", flush=True)
    check_faults(base, folder, info, expected_streams)
    server.shutdown()
