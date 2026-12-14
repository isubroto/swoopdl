"""Exercise the packaged ARM64 programs with a segmented loopback download."""

import contextlib
import hashlib
import http.server
import json
import os
from pathlib import Path
import re
import struct
import subprocess
import tempfile
import threading
import time
import zipfile


PROGRAMS = ("swoopdl", "swoopdl-cli", "swoopdl-nmhost", "swoopdl-mcp")
PAYLOAD = b"".join(hashlib.sha256(i.to_bytes(4, "little")).digest() for i in range(262144))
CHECKSUM = hashlib.sha256(PAYLOAD).hexdigest()


class RangeHandler(http.server.BaseHTTPRequestHandler):
    def respond(self, send_body):
        first, last = 0, len(PAYLOAD) - 1
        request = self.headers.get("Range")
        if request:
            first_text, last_text = re.fullmatch(r"bytes=(\d+)-(\d*)", request).groups()
            first = int(first_text)
            if last_text:
                last = min(last, int(last_text))
            self.send_response(206)
            self.send_header("Content-Range", f"bytes {first}-{last}/{len(PAYLOAD)}")
            if send_body:
                self.server.range_starts.add(first)
        else:
            self.send_response(200)
        self.send_header("Accept-Ranges", "bytes")
        self.send_header("Content-Length", str(last - first + 1))
        self.end_headers()
        if send_body:
            with contextlib.suppress(ConnectionError):
                self.wfile.write(PAYLOAD[first:last + 1])

    def do_HEAD(self):
        self.respond(False)

    def do_GET(self):
        self.respond(True)

    def log_message(self, *_):
        pass


def verify_download(cli, output):
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), RangeHandler) as server:
        server.range_starts = set()
        thread = threading.Thread(target=server.serve_forever)
        thread.start()
        try:
            url = f"http://127.0.0.1:{server.server_port}/fixture.bin"
            subprocess.run(
                [cli, "get", url, "--direct", "-c", "4", "-o", output, "--checksum", CHECKSUM],
                check=True, timeout=120,
            )
            assert output.read_bytes() == PAYLOAD, "The downloaded bytes differ from the fixture."
            assert len(server.range_starts) > 1, "The CLI did not request multiple byte ranges."
        finally:
            server.shutdown()
            thread.join()


def verify_binary(path, windows):
    with path.open("rb") as stream:
        if windows:
            assert stream.read(2) == b"MZ", path
            stream.seek(60)
            stream.seek(struct.unpack("<I", stream.read(4))[0])
            assert stream.read(6) == b"PE\x00\x00\x64\xaa", f"Expected ARM64 PE: {path}"
        else:
            header = stream.read(20)
            assert header[:6] == b"\x7fELF\x02\x01" and header[18:] == b"\xb7\x00", f"Expected AArch64 ELF: {path}"


def verify_package(binaries, work, label, windows=False):
    suffix = ".exe" if windows else ""
    for program in PROGRAMS:
        verify_binary(binaries / (program + suffix), windows)
    extension = binaries / "extension"
    if not extension.is_dir():
        extension = binaries.parent / "share/swoopdl/extension"
    with zipfile.ZipFile(extension / "sdl-firefox.xpi") as xpi:
        extension_id = json.loads(xpi.read("manifest.json"))["browser_specific_settings"]["gecko"]["id"]
    request = b'{"hello":true}'
    response = subprocess.check_output(
        [binaries / ("swoopdl-nmhost" + suffix), "smoke.firefox.json", extension_id],
        input=struct.pack("<I", len(request)) + request, timeout=20,
    )
    (size,) = struct.unpack("<I", response[:4])
    assert len(response[4:]) == size and json.loads(response[4:]).get("version"), "Native host did not answer hello."
    verify_download(binaries / ("swoopdl-cli" + suffix), work / f"{label}.bin")
    print(f"{label}: ARM64 binaries, native messaging, and segmented download passed", flush=True)


def uninstall_windows(install):
    uninstaller = install / "unins000.exe"
    subprocess.run([uninstaller, "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"],
                   check=True, timeout=120)
    # Inno Setup exits the original process before its temporary copy deletes the executable.
    deadline = time.monotonic() + 30
    while uninstaller.exists():
        if time.monotonic() >= deadline:
            raise TimeoutError(f"Inno Setup did not remove {uninstaller}")
        time.sleep(0.1)


def verify_windows(package, work):
    for suffix in (".zip", "-portable.zip"):
        archive = package.with_name(package.name + suffix)
        with zipfile.ZipFile(archive) as bundle:
            bundle.extractall(work)
        verify_package(work / archive.stem, work, archive.stem, windows=True)
    install = work / "installed"
    setup = package.with_name(package.name + "-setup.exe")
    subprocess.run(
        [setup, "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CURRENTUSER",
         "/TASKS=", "/MERGETASKS=!startup,!browser,!torrents,!desktopicon",
         f"/DIR={install}", f"/LOG={work / 'setup.log'}"],
        check=True, timeout=120,
    )
    try:
        verify_package(install, work, "installer", windows=True)
    finally:
        uninstall_windows(install)


def verify_linux(package, work):
    for kind in ("tar.gz", "AppImage", "deb", "rpm"):
        artifact = package.with_name(f"{package.name}.{kind}")
        extracted = work / kind
        extracted.mkdir()
        if kind == "tar.gz":
            subprocess.run(["tar", "-xzf", artifact, "-C", extracted], check=True)
            binaries = extracted / package.name
        elif kind == "AppImage":
            verify_binary(artifact, windows=False)
            subprocess.run([artifact, "--appimage-extract"], cwd=extracted, check=True,
                           stdout=subprocess.DEVNULL)
            binaries = extracted / "squashfs-root/usr/bin"
        elif kind == "deb":
            assert subprocess.check_output(["dpkg-deb", "-f", artifact, "Architecture"], text=True).strip() == "arm64"
            subprocess.run(["dpkg-deb", "-x", artifact, extracted], check=True)
            binaries = extracted / "usr/bin"
        else:
            assert subprocess.check_output(["rpm", "-qp", "--qf", "%{ARCH}", artifact], text=True) == "aarch64"
            archive = subprocess.check_output(["rpm2cpio", artifact])
            subprocess.run(["cpio", "-idm", "--quiet"], input=archive, cwd=extracted, check=True)
            binaries = extracted / "usr/bin"
        verify_package(binaries, work, kind)


if __name__ == "__main__":
    root = Path(__file__).resolve().parents[2]
    version = re.search(r'^version\s*=\s*"([^"]+)"', (root / "Cargo.toml").read_text(), re.M)[1]
    windows = os.name == "nt"
    platform = "windows-arm64" if windows else "linux-aarch64"
    with tempfile.TemporaryDirectory(prefix="swoopdl-arm64-") as temp:
        verify = verify_windows if windows else verify_linux
        verify(root / "target/dist" / f"Swoopdl-{version}-{platform}", Path(temp))
