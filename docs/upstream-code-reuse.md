# MDM code reuse in Swoopdl

This inventory records completed ports and MDM features worth reusing. File links point to the reviewed MDM snapshot at [`f8f341e`](https://github.com/anefzaoui/misterdownloadmanager/commit/f8f341e45b93af20a95890f63752522cb464bbc3), based on [MDM 0.6.0](https://github.com/anefzaoui/misterdownloadmanager/releases/tag/v0.6.0). Pending entries use committed SDL `c2502bd`. Patch links show the actual changed files and integration points.

## Completed ports

### FTP folders and HTTP directory indexes

Link Grabber imports folder trees into editable packages. The port uses [upstream commit 1783656](https://github.com/anefzaoui/misterdownloadmanager/tree/1783656c2da093d0f402bed3969c61a1152c1b0f/crates) under GPL-3.0-or-later. It adapts `engine/src/folder.rs`, listing routines from `engine/src/ftp.rs` and `engine/src/html.rs`, `engine/tests/folder.rs`, and the lab server's `tree.rs`, `ftp.rs` and `server.rs` fixtures. SDL uses its own metadata client, retry policy, Link Grabber dialog and queue. No new dependencies.

### Download several remote ZIP entries as one resumable job

On 2026-12-20 Swoopdl adapted the selection, path validation, aggregate progress and per-entry resume loop from [MDM remotezip.rs](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656/crates/engine/src/remotezip.rs) and the [multi-entry resume test](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656/crates/engine/tests/remotezip.rs) under GPL-3.0-or-later.

[ZIP preview](../crates/app/src/remote_zip.rs) offers immediate or queued downloads. One history row stores the selected paths, sizes and CRCs. [The worker](../crates/app/src/remote_zip/batch.rs) checks the new directory by name and verifies local files before skipping them. It restarts an interrupted entry from its beginning. Conflicting files stop the job. [The range reader](../crates/extract/src/remote_zip.rs) streams entries into temporary files and publishes verified outputs without replacing existing paths. The app reuses the workspace dependency crc32fast (MIT or Apache-2.0).

### Verify completed ZIP, 7z, and RAR archives. Refetch damaged ZIP ranges.

Implemented and tested on Windows. Desktop tests covered completed ZIP, 7z, and RAR downloads, ZIP repair, and cancellation. Real HTTP tests covered retry and preservation of the original on failure.

Swoopdl carries adapted archive-checking and volume-discovery code from MDM commit [`6f21aba`](https://github.com/anefzaoui/misterdownloadmanager/commit/6f21aba). The ZIP checker validates local entry boundaries before decompression and checks expanded lengths and CRCs. 7z and RAR use the user's installed 7-Zip executable.

MDM's repair code moves the finished file back into the resume pipeline. Swoopdl uses MDM's damaged-entry range mapping and implements its own HTTP retries, desktop queue, and staged replacement. It retains the downloaded file at its final path until the staged ZIP passes verification and any configured malware scan. ZIP volume checks reuse the workspace's `crc32fast` dependency (MIT or Apache-2.0). Swoopdl neither links nor bundles 7-Zip or UnRAR for this feature.

[Archive checker](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/crates/extract/src/check.rs) · [Repair engine](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/crates/engine/src/repair.rs) · [Desktop flow](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/crates/app/src/archtest.rs) · [End-to-end tests](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/crates/engine/tests/e2e.rs) · [Original patch](https://github.com/anefzaoui/misterdownloadmanager/commit/6f21aba)

### Export and restore the complete download list

**Tasks → Export/Import → Download list backup** saves non-private download entries, queues and their order, and custom categories to a versioned SwoopDL JSON file. Restore merges entries into the current list and remaps IDs. It leaves unfinished downloads stopped and switches off imported queue schedules and completion actions. If a destination is unavailable, unsafe, or occupied by another file, the restored entry uses `Restored downloads` under the local General category folder (Options → Save to).

SwoopDL adapted MDM's schedule reset and destination checks and followed its additive merge and ID-remapping design. SwoopDL implements its own bounded I/O, atomic export and list commit, retry identity, worker cancellation, and menu flow. Windows tests covered real-file round trips, collisions, duplicate detection, credential and private-row handling, interruption, malformed and oversized input, and 100,000 entries. No dependencies were added. The upstream and adapted code use GPL-3.0-or-later.

The backup records guarded Site Grabber and debrid entries as history because they depend on local projects and accounts. Downloaded files, partial data, local torrent metainfo, and application-wide preferences stay on the originating installation. Use **Back up settings** separately for portable preferences. The SwoopDL JSON format is versioned independently of MDM and has a 512 MiB limit. It retains download URLs, which can include signed links.

[MDM implementation](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/crates/app/src/listbackup.rs) · [SwoopDL implementation](../crates/app/src/listbackup.rs)

### Move an unfinished download to another machine

Stop a resumable HTTP(S) or FTP download. Choose **Tasks → Export → Unfinished download** or right-click the row. Copy the `.sdlpart` package to another installation. Choose **Tasks → Import → Unfinished download**, select a new destination, review the stopped row and choose **Resume**. Keep the original until the finished file is verified.

Swoopdl adapted MDM’s eligibility checks, range copying, limits, ZIP layout and stopped-row reconstruction on 2026-12-18 under GPL-3.0-or-later. [Direct transfers](../crates/app/src/partpack.rs) check the state version, source identity and contiguous segment map. The native format includes a SHA-256 digest over the manifest and saved ranges. Limits are 16 TiB, 4,096 segments and 1 MiB of metadata.

- [MDM v1 compatibility](../crates/app/src/partpack/archive.rs) uses two stored ZIP entries, `mdm-unfinished.json` and `data.bin`. Select **Export for MDM** to write a .mdmpart file. Import checks both CRCs. MDM packages are unencrypted. Embedded URL logins and plaintext session data are discarded. Unsupported content encodings and incompatible resume states are refused. Browser-specific settings may need to be supplied again.
- A passphrase of at least 16 characters protects both entries of a direct .sdlpart package with ZIP AES-256. Use a unique high-entropy passphrase and share it separately. The filename and package size remain visible. Private browser downloads require encryption and stay out of saved history. The imported partial file and resume sidecar are ordinary local files. Choose a private destination.
- To carry cookies and supported cURL request headers, opt in during both export and import. These can grant account access. They stay in memory on the receiving machine for that session. The site password manager and browser cookie jar are never exported. Signed URLs, user-supplied descriptions and referrers can carry secrets even without this option.
- [BitTorrent v1 transfers](../crates/app/src/partpack/torrent.rs) include metainfo, file selection and verified pieces in an unencrypted .sdlpart file. Keep private tracker URLs confidential. Import creates a new subfolder. The torrent engine checks the pieces when resumed. Existing torrents with the same hash must be resolved separately. Limits are 10 MiB of metainfo, 65,536 files and 64 MiB per piece. Peer lists, session databases and sharing counters stay local.

Only open packages from trusted sources. Integrity checks cannot identify the sender. POST requests, guarded jobs, helper-managed downloads and eD2k remain excluded. The app uses existing workspace crates `sha2` and `sha1` 0.11 (MIT or Apache-2.0) and `zip` 9.8.2 (MIT). SHA-1 checks the existing BitTorrent v1 piece hashes.

[Windows regression tests](../crates/app/src/partpack/tests.rs) cover local HTTP and FTP servers, saved lists, changed server metadata, damaged inputs, cancellation, collisions, rollback, sparse offsets beyond 4 GiB, MDM fixtures and protected packages. The torrent test transfers missing pieces from a local peer. The opt-in [Windows picker test](../crates/app/src/partpack/tests/pickers.rs) runs with `cargo test -p sdl-app --bin swoopdl --features test-pickers partpack`.

MDM sources and tests · [`crates/app/src/partpack.rs`](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/crates/app/src/partpack.rs) · [`crates/app/src/partpack/tests.rs`](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/crates/app/src/partpack/tests.rs) · [`crates/engine/src/state.rs`](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/crates/engine/src/state.rs) · [patch](https://github.com/anefzaoui/misterdownloadmanager/commit/a41749b)

### Download one file from several verified mirrors

Swoopdl adapts the three 16 KiB sample positions and round-robin worker assignment from [upstream mirrors.rs at eb4871d](https://github.com/anefzaoui/misterdownloadmanager/blob/eb4871dae93ec2734fa4ba624b4d03a9c8b7d6e7/crates/engine/src/mirrors.rs) under GPL-3.0-or-later. The [upstream worker implementation](https://github.com/anefzaoui/misterdownloadmanager/blob/eb4871dae93ec2734fa4ba624b4d03a9c8b7d6e7/crates/engine/src/download.rs) informed the integration. No upstream crate or new dependency is required.

[Source verification](../crates/engine/src/download/parallel.rs) checks explicit HTTP(S) mirrors from Properties or Metalink. Each mirror must serve exact ranges with the same total length and matching start, middle and end samples. Requests omit the original site's headers. The scheduler reassigns failed ranges and checks the assembled file against a trusted SHA-256 or SHA-512 value before publication. A mismatch triggers a separate retry from the original source. [End-to-end tests](../crates/engine/tests/e2e.rs) cover simultaneous transfers, credential isolation, bad samples, dropped connections, cancellation, resume, opt-out and corruption beyond the samples.

### Renew expired links from their original page

SwoopDL adapted the [same-file matcher and tests](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656/crates/engine/src/sites/samefile.rs) and the [download recovery flow](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656/crates/engine/src/download.rs) under GPL-3.0-or-later. No dependencies were added.

[Page recovery](../crates/engine/src/download/renewal.rs) uses the saved Referer when enabled in Properties. After direct recovery fails, one worker reads up to 256 KiB of HTML without forwarding download headers. It looks for the same path with a fresh query or a matching filename on the same origin. A one-byte range probe must match the total size and strong ETag. Without a strong ETag, recovery requires a trusted SHA-256 or SHA-512 checksum. Existing range, overlap and final checksum checks still apply. POST, guarded captures and debrid transfers are excluded. A refused replacement can be retried manually via Refresh download address.

### Site rules and stopped-download connection settings

Swoopdl adapted [site matching, first-match selection, proxy parsing and header validation](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656/crates/ipc/src/siterules.rs) and [request overrides](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656/crates/app/src/requestedit.rs) under GPL-3.0-or-later. The CLI uses the existing workspace Serde dependency (MIT or Apache-2.0) to read settings without loading download history.

In Options > Connection > Site rules, put narrow patterns before broad ones. Each field and header takes its first match. Use `*.example.org` for subdomains or `https://example.org:8443` for one endpoint. File Properties > Connection overrides the matching rules for that HTTP(S) download. Blank fields inherit defaults. CLI `--connections` and explicit headers take precedence.

Header values are stored in plain text. Use Sites Logins for credentials. Transport headers, cookies and authentication headers are reserved. The engine strips rule headers on cross-origin redirects. Changed request fields require a strong ETag or checksum to resume partial data. Restore the previous settings if validation fails.

### Torrent file and folder priorities

Ported the [priority model, session handling and loopback tests](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656/crates/torrent/src/lib.rs) and adapted the [startup synchronization](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656/crates/app/src/torrents.rs) to SDL. Add torrent and Torrent files share SDL's folder tree. The [Apache-2.0 rqbit fork](https://github.com/anefzaoui/rqbit/tree/f0c851424a7a6b4f5a70fdb6e806efa990554419) schedules pieces by file priority. SDL keeps its existing patched uTP dependency.

### Watched torrent folder

Adapted the [folder scanner](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656/crates/app/src/torrentwatch.rs) and [Add torrent integration](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656/crates/app/src/app.rs#L19371) under GPL-3.0-or-later. The upstream torrent crate's watch module tracks swarm statistics. Folder polling lives in [SDL's app](../crates/app/src/torrentwatch.rs).

Choose a folder in **Torrent settings**. SDL scans its top level, including existing files, and waits for two matching size and modification time readings. Empty files, links and files larger than 10 MiB are skipped. SDL records offers in `watched.json` in the torrent data folder. Cancelling Add torrent dismisses that version. A change or removal followed by a later return makes it eligible again. Failed reads and imports retry after a minute.

Automatic starts use the Torrents destination and skip occupied paths. Only enable this for a trusted folder. SDL still asks before handing a torrent to a debrid account.

### Discover paired devices and send a download to another device

Adapted the [upstream remote download implementation](https://github.com/anefzaoui/misterdownloadmanager/tree/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/remote) on 2026-12-21. SDL uses its own discovery service, pairing codes, pinned HTTPS connections, and download queue. See [discovery](../crates/remote/src/discovery.rs), [sender](../crates/remote/src/client.rs), [receiver](../crates/remote/src/files.rs), [desktop dialog](../crates/app/src/send_to.rs), and [handoff tests](../crates/remote/tests/send.rs).

On the receiver, enable **Options → Remote**, apply the change, and choose **Pair a device**. On the sender, open **Options → Remote → Send to devices** or right-click a download and choose **Send to device**. Choose a discovered address or enter the receiver’s local HTTPS URL and pairing code. Pairing for sending is directional. Forget a destination on the sender or revoke its access on the receiver.

A send leaves the original in place. Retry an interrupted file by sending it again. Check the receiving list before retrying a link or a send whose final confirmation was lost. The receiver may already have accepted it.

## Pending ports

### Torrent protocol encryption and web seeds

Adapted the [MDM torrent session, URL filter and peer statistics](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656/crates/torrent/src/lib.rs) and its settings integration under GPL-3.0-or-later on 2026-12-21. SDL uses the [Apache-2.0 rqbit fork](https://github.com/anefzaoui/rqbit/tree/088b5c987a2ded11c0141cbe806e570d11e90c4f) for MSE/PE and BEP 19, retaining SDL’s patched uTP. The fork uses the existing num-bigint 0.4.8 dependency (MIT or Apache-2.0). SDL adds a web seed switch and shows only the server origin in the Peers tab.

[Loopback tests](../crates/torrent/src/tests/protocol.rs) exercise peer encryption, address filtering, web seed retries, pause and resume, and piece verification. See [torrent security](torrent-security.md) for limitations.

### Torrents and integrations

| MDM capability | Upstream source and tests | Reuse scope |
| --- | --- | --- |
| Accept aria2-compatible RPC clients. | [`crates/aria2/`](https://github.com/anefzaoui/misterdownloadmanager/tree/f8f341e45b93af20a95890f63752522cb464bbc3/crates/aria2) · [`crates/app/src/aria2.rs`](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/crates/app/src/aria2.rs) · [`crates/ipc/src/aria2.rs`](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/crates/ipc/src/aria2.rs) · [`crates/app/tests/aria2_rpc.rs`](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/crates/app/tests/aria2_rpc.rs) · [RPC patch](https://github.com/anefzaoui/misterdownloadmanager/commit/bc1564d) · [parser follow-up](https://github.com/anefzaoui/misterdownloadmanager/commit/10f979e) | Start with the upstream crate and tests. Adapt the IPC backend and settings. |
| Accept Click’n’Load packages in Link Grabber. | [`crates/cnl/`](https://github.com/anefzaoui/misterdownloadmanager/tree/f8f341e45b93af20a95890f63752522cb464bbc3/crates/cnl) · [`crates/app/src/cnl.rs`](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/crates/app/src/cnl.rs) · [Click’n’Load patch](https://github.com/anefzaoui/misterdownloadmanager/commit/79e9ad3) · [follow-up](https://github.com/anefzaoui/misterdownloadmanager/commit/2c6f8e0) | Start with the upstream crate. Adapt listener lifecycle and Link Grabber handoff. |
| Add Mega-Debrid and TorBox providers. | [`crates/debrid/src/megadebrid.rs`](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/crates/debrid/src/megadebrid.rs) · [`crates/debrid/src/torbox.rs`](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/crates/debrid/src/torbox.rs) · [Mega-Debrid patch](https://github.com/anefzaoui/misterdownloadmanager/commit/a188a11) · [TorBox patch](https://github.com/anefzaoui/misterdownloadmanager/commit/26f5b00) | Start with the provider modules. Adapt account storage, service registration, and torrent integration. |

### Desktop and platform features

| MDM capability | Upstream source and tests | Reuse scope |
| --- | --- | --- |
| Show a preview pane and play media before a transfer finishes, including HLS and DASH. | [`crates/app/src/preview.rs`](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/crates/app/src/preview.rs) · [`crates/app/src/dialogs.rs`](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/crates/app/src/dialogs.rs) · [`crates/tools/src/video.rs`](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/crates/tools/src/video.rs) · [`crates/tools/tests/hls_media.rs`](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/crates/tools/tests/hls_media.rs) · [preview pane](https://github.com/anefzaoui/misterdownloadmanager/commit/828ab8c) · [partial playback](https://github.com/anefzaoui/misterdownloadmanager/commit/aae035a) · [streamed playback](https://github.com/anefzaoui/misterdownloadmanager/commit/b38b334) | Port the pane separately. Partial playback also needs progress and media-helper plumbing. |
| Report download outcomes, failure reasons, speed, and reliability. | [`crates/app/src/stats.rs`](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/crates/app/src/stats.rs) · [`crates/app/src/statswin.rs`](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/crates/app/src/statswin.rs) · [statistics window](https://github.com/anefzaoui/misterdownloadmanager/commit/c9cc491) · [reset and opt-out](https://github.com/anefzaoui/misterdownloadmanager/commit/2391ee4) | Reuse event aggregation and reporting. Wire recording to SDL’s transfer outcomes. |
| Show active downloads in a mini window. | [`crates/app/src/minimode.rs`](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/crates/app/src/minimode.rs) · [`crates/app/src/traypanel.rs`](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/crates/app/src/traypanel.rs) · [patch](https://github.com/anefzaoui/misterdownloadmanager/commit/513b412) | Start with the mini-window module and adapt tray commands and renderer integration. |
| Defer pop-ups during fullscreen use, presentations, or screen lock. | [`crates/app/src/hold.rs`](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/crates/app/src/hold.rs) · [`crates/app/src/win32.rs`](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/crates/app/src/win32.rs) · [patch](https://github.com/anefzaoui/misterdownloadmanager/commit/0e760ba) | Start with the deferral state machine. Verify the OS signals and notification queue hooks. |
| Build a native Android app with background transfers. | [`android/`](https://github.com/anefzaoui/misterdownloadmanager/tree/f8f341e45b93af20a95890f63752522cb464bbc3/android) · [`crates/android/`](https://github.com/anefzaoui/misterdownloadmanager/tree/f8f341e45b93af20a95890f63752522cb464bbc3/crates/android) · [`.github/workflows/android.yml`](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/.github/workflows/android.yml) · [Android UI patch](https://github.com/anefzaoui/misterdownloadmanager/commit/3e4709e) | Port the Android target, Rust bridge, UI, background service, and build workflow together. |
| Build Windows x86 and Windows 7 SP1 editions. | [`.github/workflows/release.yml`](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/.github/workflows/release.yml) · [`.github/workflows/win7-toolchain.yml`](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/.github/workflows/win7-toolchain.yml) · [`crates/tools/src/win7.rs`](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/crates/tools/src/win7.rs) · [Windows 7 patch](https://github.com/anefzaoui/misterdownloadmanager/commit/c48053e) | Reuse target and packaging configuration with the renderer, compatibility, and updater changes. |

## How to reuse the code

1. Use the pinned source links for the reviewed implementation. Open the patch to find dependency changes, call sites, and tests.
2. Copy self-contained modules with their tests where types and licenses match. Adapt feature changes that span the engine, app, IPC, or platform layers to SDL’s versions and interfaces.
3. Record the upstream commit and imported paths in the port commit or PR. Run the imported regression tests and SDL tests for the touched crates.

```powershell
git clone --filter=blob:none --no-checkout https://github.com/anefzaoui/misterdownloadmanager.git ../mdm-upstream
git -C ../mdm-upstream show --stat 6f21aba
git -C ../mdm-upstream show "f8f341e45b93af20a95890f63752522cb464bbc3:crates/engine/src/repair.rs"
```

SDL credits MDM as its upstream. Both manifests declare GPL-3.0-or-later. Preserve applicable copyright and license notices, mark modified files with the change date, and meet Corresponding Source requirements when distributing binaries. Check file-level terms for bundled third-party material. [SDL attribution](../ATTRIBUTION.md#upstream-acknowledgement) · [SDL manifest](../Cargo.toml#L10) · [MDM manifest](https://github.com/anefzaoui/misterdownloadmanager/blob/f8f341e45b93af20a95890f63752522cb464bbc3/Cargo.toml) · [GPLv3 sections 4–6](https://www.gnu.org/licenses/gpl-3.0.en.html#section4)

The unported entries are based on static source review.
