# Experimental Apple Silicon releases

GitHub Releases hosts `Swoopdl-<version>-macos-arm64-experimental.dmg`.
The app is ad-hoc signed. This build uses no Apple Developer Program
membership or notarization credentials.

Run **Release** with `publish=false` to build a candidate. Download the
`release-macos` artifact for the disk image, checksum, and debug symbols.
CI mounts the image, copies the app, verifies its architecture and signature,
runs the installed CLI, and tests updater asset selection and the Safari relay.

## On an Apple Silicon Mac

1. Run `shasum -a 256 -c SHA256SUMS-macos.txt` in the extracted artifact folder.
   Open the disk image and drag Swoopdl to **Applications**. Open it from
   Finder and confirm the version. Gatekeeper may block first launch because
   the app is ad-hoc signed. For a copy you verified, use the per-app
   **Open Anyway** option in **System Settings → Privacy & Security** if needed.
2. On macOS 14 or later, enable Safari's developer testing option for unsigned
   extensions, then enable Swoopdl in Safari's extension settings. Enable
   advanced browser integration and select Safari in Swoopdl. Grant the
   extension access to a test site, then download a configured file type.
   Confirm Swoopdl receives the download and saves the file.
3. Once GitHub Releases lists the new version, start a previous version from
   a writable **Applications** folder. Save a setting and add a download.
   Use **Help → Check for updates → Update now**. Confirm the app restarts on
   the new version, retains the setting and download, and still receives a
   download from Safari. Record both app versions and the macOS version.

## Publish on GitHub

With `publish=true`, the workflow includes the experimental disk image when
the macOS job succeeds. For a manual upload, attach the disk image,
`SHA256SUMS.txt`, and its detached OpenPGP signature `SHA256SUMS.txt.sig`
to the same GitHub release. The manifest must include the exact disk image
filename. The updater verifies the signature with Swoopdl's release key.
