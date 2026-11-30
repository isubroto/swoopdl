"""Integration checks for the locally distributed extension and setup helper.

Run pack.ps1 first, then: python tools/extension/test-bundle.py
"""
import json
import io
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
import zipfile

ROOT = Path(__file__).resolve().parents[2]
BUNDLE = ROOT / "target/extension/bundle"
BASH = shutil.which("bash") if os.name != "nt" else shutil.which("bash", path=r"C:\Program Files\Git\bin")


class BundleTests(unittest.TestCase):
    def test_offline_archive_contains_matching_browser_packages_and_helpers(self):
        self.assertTrue((ROOT / "target/extension/sdl-local.zip").is_file(), "Offline bundle has not been built")
        with zipfile.ZipFile(ROOT / "target/extension/sdl-local.zip") as archive:
            names = set(archive.namelist())
            for name in ("chromium/manifest.json", "firefox/manifest.json", "safari/manifest.json",
                         "sdl-chromium.zip", "sdl-firefox.xpi", "sdl-safari.zip", "install-local.ps1",
                         "install-local.sh", "README.txt", "Set up browser extension.command"):
                self.assertIn(name, names)
            chromium = json.loads(archive.read("chromium/manifest.json"))
            self.assertEqual(chromium, json.loads((BUNDLE / "chromium/manifest.json").read_text("utf-8")))
            if (BUNDLE / "sdl-chromium.crx").is_file():
                self.assertIn("sdl-chromium.crx", names)
                with zipfile.ZipFile(io.BytesIO(archive.read("sdl-chromium.crx"))) as crx:
                    manifest = json.loads(crx.read("manifest.json"))
                    self.assertEqual(chromium["version"], manifest["version"])
                    self.assertNotEqual(chromium["key"], manifest["key"])
            with zipfile.ZipFile(io.BytesIO(archive.read("sdl-safari.zip"))) as safari:
                manifest = json.loads(safari.read("manifest.json"))
                self.assertEqual(chromium["version"], manifest["version"])
                self.assertIn("safari", manifest["browser_specific_settings"])
        with zipfile.ZipFile(BUNDLE / "sdl-firefox.xpi") as firefox:
            manifest = json.loads(firefox.read("manifest.json"))
        self.assertEqual(chromium["version"], manifest["version"])
        self.assertIn("nativeMessaging", manifest["permissions"])

    @unittest.skipUnless(BASH, "requires Bash")
    def test_unix_inspection_does_not_register_host_or_launch_browser(self):
        with tempfile.TemporaryDirectory(prefix="swoopdl bundle ") as temp:
            package = Path(temp) / "extension"
            shutil.copytree(BUNDLE, package)
            result = subprocess.run([BASH, str(package / "install-local.sh"), "--check-only"],
                                    capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn("nothing launched or registered", result.stdout)

    @unittest.skipUnless(BASH, "requires Bash")
    def test_unix_setup_rejects_missing_packages_before_registering(self):
        with tempfile.TemporaryDirectory(prefix="swoopdl bundle ") as temp:
            script = Path(temp) / "install-local.sh"
            shutil.copyfile(BUNDLE / script.name, script)
            result = subprocess.run([BASH, str(script), "--check-only"], capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("Missing bundled file", result.stderr)

    @unittest.skipUnless(BASH, "requires Bash")
    def test_unix_setup_rejects_unknown_browser_family(self):
        result = subprocess.run([BASH, str(BUNDLE / "install-local.sh"), "--browser", "unknown"],
                                capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Use auto, chromium, or firefox", result.stderr)

    @unittest.skipUnless(os.name == "nt" and shutil.which("pwsh"), "requires Windows PowerShell")
    def test_windows_repair_only_registers_the_selected_installation(self):
        compiler = Path(os.environ["WINDIR"]) / "Microsoft.NET/Framework64/v4.0.30319/csc.exe"
        if not compiler.is_file():
            self.skipTest("requires the .NET Framework test compiler")
        with tempfile.TemporaryDirectory(prefix="swoopdl repair ") as temp:
            folder = Path(temp)
            command = ["pwsh", "-NoProfile", "-File", str(BUNDLE / "install-local.ps1"),
                       "-RepairOnly", "-AppDir", str(folder), "-NoPause"]
            missing = subprocess.run(command, capture_output=True, text=True)
            self.assertNotEqual(missing.returncode, 0)
            self.assertIn("must both be present", missing.stderr)
            source = folder / "HostFixture.cs"
            source.write_text('''using System;
using System.IO;
class HostFixture {
    static int Main(string[] args) {
        File.WriteAllText(Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "called.txt"),
                          String.Join(" ", args));
        return 0;
    }
}
''', encoding="utf-8")
            subprocess.run([str(compiler), "/nologo", f"/out:{folder / 'swoopdl-nmhost.exe'}", str(source)],
                           check=True, capture_output=True, text=True)
            (folder / "swoopdl.exe").touch()
            repaired = subprocess.run(command, capture_output=True, text=True)
            self.assertEqual(repaired.returncode, 0, repaired.stdout + repaired.stderr)
            self.assertEqual((folder / "called.txt").read_text("utf-8"), "--register")

    @unittest.skipUnless(BASH, "requires Bash")
    def test_unix_setup_registers_local_host_and_opens_internal_browser_page(self):
        with tempfile.TemporaryDirectory(prefix="swoopdl bundle ") as temp:
            base = Path(temp)
            package = base / "extension"
            shutil.copytree(BUNDLE, package)
            log = base / "calls.txt"
            for name in ("swoopdl", "swoopdl-nmhost", "google-chrome"):
                script = base / name
                script.write_text('#!/bin/sh\nprintf "%s\\n" "$0 $*" >> "$SWOOPDL_SETUP_TEST_LOG"\n', encoding="utf-8", newline="\n")
                script.chmod(0o755)
            env = dict(os.environ, SWOOPDL_SETUP_TEST_LOG=log.as_posix(), PATH=str(base) + os.pathsep + os.environ["PATH"])
            result = subprocess.run([BASH, str(package / "install-local.sh"), "--browser", "chromium", "--no-pause"],
                                    capture_output=True, text=True, env=env)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            calls = log.read_text("utf-8")
            self.assertIn("swoopdl-nmhost --register", calls)
            self.assertIn("google-chrome chrome://extensions", calls)
            self.assertNotIn("https://", calls)

    @unittest.skipUnless(BASH, "requires Bash")
    def test_unix_explicit_app_bundle_is_found_from_separate_extension_folder(self):
        with tempfile.TemporaryDirectory(prefix="swoopdl path ") as temp:
            app = Path(temp) / "Swoopdl.app"
            executables = app / "Contents/MacOS"
            executables.mkdir(parents=True)
            for name in ("swoopdl", "swoopdl-nmhost"):
                (executables / name).write_text("#!/bin/sh\nexit 99\n", encoding="utf-8", newline="\n")
                (executables / name).chmod(0o755)
            result = subprocess.run([BASH, str(BUNDLE / "install-local.sh"), "--check-only", "--app-dir", app.as_posix()],
                                    capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn("Swoopdl.app/Contents/MacOS/swoopdl-nmhost", result.stdout)

    @unittest.skipUnless(os.name == "nt" and shutil.which("pwsh"), "requires Windows PowerShell")
    def test_windows_finds_native_host_in_both_vendor_install_locations(self):
        with tempfile.TemporaryDirectory(prefix="swoopdl path ") as temp:
            base = Path(temp)
            env = dict(os.environ, ProgramW6432=str(base / "Program Files"),
                       ProgramFiles=str(base / "Program Files"))
            env["ProgramFiles(x86)"] = str(base / "Program Files (x86)")
            for key in ("ProgramFiles(x86)", "ProgramFiles"):
                install = Path(env[key]) / "SubrotoSaha/sdl"
                install.mkdir(parents=True)
                for name in ("swoopdl.exe", "swoopdl-nmhost.exe"):
                    (install / name).touch()
                result = subprocess.run(["pwsh", "-NoProfile", "-File", str(BUNDLE / "install-local.ps1"),
                                         "-CheckOnly", "-NoPause"], capture_output=True, text=True, env=env)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertIn(str(install / "swoopdl-nmhost.exe"), result.stdout)


if __name__ == "__main__":
    unittest.main()
