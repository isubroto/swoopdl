# MDM code reuse in Swoopdl

This inventory compares [MDM 0.6.1](https://github.com/anefzaoui/misterdownloadmanager/releases/tag/v0.6.1) ([`1783656`](https://github.com/anefzaoui/misterdownloadmanager/commit/1783656c2da093d0f402bed3969c61a1152c1b0f), 2026-12-20) with SDL `6b7b32e`. The [release notes](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/CHANGELOG.md#061---2026-12-20) describe changes since 0.6.0. Pending source links use the release commit. Completed ports retain their original source references, including later snapshots.

## Completed ports

### Download list recovery after a downgrade

Swoopdl adapts the writer marker, protected snapshot, recent set-aside lookup, merge and downgrade tests from [MDM store.rs at 06d7ec44](https://github.com/anefzaoui/misterdownloadmanager/blob/06d7ec447555e074ee16ea55a4c8bc2a767f0d13/crates/app/src/store.rs#L383) under GPL-3.0-or-later. [Recovery](../crates/app/src/store/recovery.rs) uses the download ID counter and reused IDs to recognize resets. It matches downloads by URL and destination, remaps queue membership and saves the replaced list as `downloads.json.older.bak` before committing recovery. The snapshot contains the same filtered data as the main list. No new dependencies.

### Disk space for concurrent downloads

Swoopdl adapts the volume identifiers, allocated file size checks, reservation guards and concurrency tests from [MDM disk.rs at 06d7ec44](https://github.com/anefzaoui/misterdownloadmanager/blob/06d7ec447555e074ee16ea55a4c8bc2a767f0d13/crates/engine/src/disk.rs) under GPL-3.0-or-later. The [download integration](../crates/engine/src/download.rs) also accounts for existing parts on resume. HTTP, FTP and eD2k jobs in one process share the check. The engine reads allocated blocks before querying free space and counts one 128 MiB margin per check. No new dependencies.

Unknown sizes and unavailable volume probes retain best-effort behavior. The check does not reserve physical blocks or coordinate separate processes.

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

### Accept aria2-compatible RPC clients

Adapted [upstream 1783656](https://github.com/anefzaoui/misterdownloadmanager/tree/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/aria2) under GPL-3.0-or-later. Imported `crates/aria2/`, `crates/ipc/src/aria2.rs`, `crates/app/src/aria2.rs`, `crates/app/tests/aria2_rpc.rs` and the related model, settings, headless and command handling changes. SDL uses its own connection rules, file naming, torrent lookup and Options dialog. See [server setup](server.md#connect-an-aria2-client).

### Accept Click’n’Load packages in Link Grabber

Adapted [the listener and decoder](https://github.com/anefzaoui/misterdownloadmanager/tree/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/cnl) and [desktop consent flow](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/app/src/cnl.rs) on 2026-12-21. SDL listens on 127.0.0.1:9666 only when enabled on the desktop. It accepts `/flash/add` and `/flash/addcrypted2`, keeps each post together with its first archive password, and skips automatic link checks. Turning the listener off clears pending posts and site decisions. As upstream, DLC containers, JavaScript execution and JDownloader detection probes are unsupported.

### Mega-Debrid and TorBox

Adapted [the upstream provider modules and tests](https://github.com/anefzaoui/misterdownloadmanager/tree/95447fa/crates/debrid) and download lab endpoints under GPL-3.0-or-later on 2026-12-23. SDL uses its existing account store, download engine and torrent queue. The existing workspace dependency chrono 0.4.45 (MIT or Apache-2.0) parses TorBox timestamps.

[Local tests](../crates/debrid/tests/services.rs) cover sign-in, link handling, cancellation, retries and downloaded bytes. [Torrent tests](../crates/debrid/tests/torrents.rs) cover TorBox transfers and exclude Mega-Debrid from magnet routing. Paid accounts remain unverified. See [account setup](debrid.md).

### Torrent protocol encryption and web seeds

Adapted the [MDM torrent session, URL filter and peer statistics](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656/crates/torrent/src/lib.rs) and its settings integration under GPL-3.0-or-later on 2026-12-21. SDL uses the [Apache-2.0 rqbit fork](https://github.com/anefzaoui/rqbit/tree/088b5c987a2ded11c0141cbe806e570d11e90c4f) for MSE/PE and BEP 19, retaining SDL’s patched uTP. The fork uses the existing num-bigint 0.4.8 dependency (MIT or Apache-2.0). SDL adds a web seed switch and shows only the server origin in the Peers tab.

[Loopback tests](../crates/torrent/src/tests/protocol.rs) exercise peer encryption, address filtering, web seed retries, pause and resume, and piece verification. See [torrent security](torrent-security.md) for limitations.

### Balance parallel connections by speed

Swoopdl adapts the [segment planner](https://github.com/anefzaoui/misterdownloadmanager/blob/06d7ec447555e074ee16ea55a4c8bc2a767f0d13/crates/engine/src/planner.rs) and [unequal-speed tests](https://github.com/anefzaoui/misterdownloadmanager/blob/06d7ec447555e074ee16ea55a4c8bc2a767f0d13/crates/engine/src/planner/tests.rs#L920) under GPL-3.0-or-later. The [local planner](../crates/engine/src/planner.rs) estimates time remaining from claimed bytes and assigns a larger share to the faster worker. With no speed samples, it halves the largest eligible range. Speed measurements stay in memory and reset on resume. The Connection setting **Balance by speed** defaults to on. No new dependencies.

### Save subtitles without downloading the video

Adapted the [subtitle selector, language matching and tests](https://github.com/anefzaoui/misterdownloadmanager/blob/06d7ec447555e074ee16ea55a4c8bc2a767f0d13/crates/tools/src/resolve.rs#L586), desktop selection behavior and browser menu translations from MDM on 2026-12-23 (GPL-3.0-or-later). SDL passes the browser request to the desktop picker through native messaging. The picker honors an existing subtitle choice, then tries the interface language, spoken language and first available track. The [subtitle worker](../crates/tools/src/video/subtitles.rs) stages yt-dlp output, checks for complete files and publishes without overwriting existing paths.

### MCP video picker and shared video links

Adapted [download_video](https://github.com/anefzaoui/misterdownloadmanager/blob/06d7ec44/crates/mcp/src/lib.rs#L375) and [share URL rules](https://github.com/anefzaoui/misterdownloadmanager/blob/06d7ec44/crates/ipc/src/pages.rs#L44) on 2026-12-23. [SDL MCP](../crates/mcp/src/lib.rs) waits for the desktop picker to open. [Add URL](../crates/tools/src/pages.rs) recognizes TikTok short links and Facebook shared reels and videos. Tests cover [stdio](../crates/mcp/tests/stdio.rs), [IPC](../crates/ipc/src/lib.rs), and URL matching.

## Pending ports

This list covers missing behavior and improvements beyond SDL’s current capabilities. Equivalent SDL implementations are excluded.

**Upstream source and tests**

Each `path:line` link opens the cited file in MDM `v0.6.1` (`1783656`). The test links identify upstream coverage. They do not establish that SDL passes those tests.

### Advanced features in MDM 0.6.1

| What MDM adds | Where SDL falls short | **Upstream source and tests** |
| --- | --- | --- |

### Missing safeguards and fixes from MDM 0.6.1

| What MDM adds | Where SDL falls short | **Upstream source and tests** |
| --- | --- | --- |
| Stop automatic sharing when a completed torrent has missing pieces. Require explicit Resume before downloading them again. | [SDL selects completed torrents](../crates/app/src/app.rs) by status and sharing limits. [Automatic sharing](../crates/app/src/torrents.rs) calls ordinary resume without checking that the files remain complete. | **Source**<br>Sharing [`crates/app/src/app.rs:10980`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/app/src/app.rs#L10980)<br>stop unintended downloads [`crates/app/src/app.rs:4854`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/app/src/app.rs#L4854)<br>**Tests**<br>deleted file [`crates/app/tests/finished_torrent_files_gone.rs:127`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/app/tests/finished_torrent_files_gone.rs#L127)<br>missing pieces [`crates/app/tests/finished_torrent_files_gone.rs:205`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/app/tests/finished_torrent_files_gone.rs#L205) |
| Start new playlist, batch or Link Grabber entries while keeping manually paused jobs paused. | [SDL’s add actions](../crates/app/src/app.rs) call `start_queue`, which clears `stopped_by_hand` for every member. Only explicit Start Queue should do that. | **Source**<br>Queue start [`crates/app/src/app.rs:13467`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/app/src/app.rs#L13467)<br>**Tests**<br>manual pause [`crates/app/src/app.rs:27858`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/app/src/app.rs#L27858) |
| Automatically extract a second archive downloaded to the same path after the first was extracted and deleted. | [SDL’s extraction queue](../crates/app/src/extractq.rs) remembers successful paths for the session. The second download needs manual extraction. | **Source**<br>Extraction [`crates/app/src/extractq.rs:151`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/app/src/extractq.rs#L151)<br>**Tests**<br>reused filename [`crates/app/src/extractq.rs:1321`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/app/src/extractq.rs#L1321) |
| Honor direct mode for yt-dlp and gallery-dl even when the parent environment defines a proxy. | With no adapter selected, [SDL’s helper launcher](../crates/tools/src/proc.rs) passes no proxy override for `Proxy::None`. Helpers can still inherit proxy variables. | **Source**<br>Direct mode [`crates/tools/src/proc.rs:726`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/tools/src/proc.rs#L726)<br>**Tests**<br>inherited proxy [`crates/tools/src/proc.rs:2808`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/tools/src/proc.rs#L2808) |
| Explain why a playlist stopped early even when yt-dlp exits successfully. | [SDL](../crates/tools/src/playlist.rs) passes `--no-warnings` and records a failure only for an unsuccessful exit. A partial list can look complete. | **Source**<br>Warnings [`crates/tools/src/playlist.rs:350`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/tools/src/playlist.rs#L350)<br>dialog [`crates/app/src/playlistdlg.rs:436`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/app/src/playlistdlg.rs#L436)<br>**Tests**<br>short playlist [`crates/app/src/playlistdlg.rs:1006`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/app/src/playlistdlg.rs#L1006) |
| Leave small Firefox downloads in the browser when the server sends `Content-Encoding: identity`. | [SDL’s extension](../extension/background.js) treats any encoding header as an unknown size. That skips the minimum-size rule despite a usable Content-Length. | **Source**<br>Encoding check [`extension/background.js:3858`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/extension/background.js#L3858)<br>**Tests**<br>Firefox size threshold [`tools/extension/test.mjs:5909`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/tools/extension/test.mjs#L5909) |

### Desktop and platform features

| MDM capability | **Upstream source and tests** | Reuse scope |
| --- | --- | --- |
| Show a preview pane and play media before a transfer finishes, including HLS and DASH. | **Source**<br>[`crates/app/src/preview.rs:484`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/app/src/preview.rs#L484)<br>[`crates/app/src/dialogs.rs`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/app/src/dialogs.rs)<br>[`crates/tools/src/video.rs:123`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/tools/src/video.rs#L123)<br>[`crates/tools/tests/hls_media.rs`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/tools/tests/hls_media.rs)<br>[preview pane](https://github.com/anefzaoui/misterdownloadmanager/commit/828ab8c)<br>[partial playback](https://github.com/anefzaoui/misterdownloadmanager/commit/aae035a)<br>[streamed playback](https://github.com/anefzaoui/misterdownloadmanager/commit/b38b334)<br>**Tests**<br>thumbnail sizing [`crates/app/src/preview.rs:1131`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/app/src/preview.rs#L1131)<br>stream playback [`crates/tools/tests/hls_media.rs:553`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/tools/tests/hls_media.rs#L553) | Port the pane separately. Partial playback also needs progress and media-helper plumbing. |
| Report failures, removals, speed and reliability. | **Source**<br>[`crates/app/src/stats.rs:98`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/app/src/stats.rs#L98)<br>[`crates/app/src/statswin.rs:70`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/app/src/statswin.rs#L70)<br>[statistics window](https://github.com/anefzaoui/misterdownloadmanager/commit/c9cc491)<br>[reset and opt-out](https://github.com/anefzaoui/misterdownloadmanager/commit/2391ee4)<br>**Tests**<br>outcome totals [`crates/app/src/stats.rs:682`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/app/src/stats.rs#L682)<br>opt-out [`crates/app/src/stats.rs:606`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/app/src/stats.rs#L606) | Extend [SDL’s completed-download totals](../crates/app/src/statistics.rs) with outcome history. Preserve the private-download exclusion. |
| Keep a resizable list of active transfers visible with the main window hidden. Pause, resume or cancel individual jobs. | **Source**<br>[`crates/app/src/minimode.rs:169`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/app/src/minimode.rs#L169)<br>[`crates/app/src/traypanel.rs:356`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/app/src/traypanel.rs#L356)<br>[patch](https://github.com/anefzaoui/misterdownloadmanager/commit/513b412)<br>**Tests**<br>active rows [`crates/app/src/minimode.rs:376`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/app/src/minimode.rs#L376)<br>window geometry [`crates/app/src/minimode.rs:417`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/app/src/minimode.rs#L417) | Reuse the transfer rows and controls. [SDL’s floating drop target](../crates/app/src/droptarget.rs) accepts links and files. It has no transfer list. |
| Defer pop-ups during fullscreen use, presentations, or screen lock. | **Source**<br>[`crates/app/src/hold.rs:159`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/app/src/hold.rs#L159)<br>[`crates/app/src/win32.rs:7348`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/app/src/win32.rs#L7348)<br>[patch](https://github.com/anefzaoui/misterdownloadmanager/commit/0e760ba)<br>**Tests**<br>busy state [`crates/app/src/hold.rs:300`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/app/src/hold.rs#L300)<br>display order [`crates/app/src/hold.rs:320`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/app/src/hold.rs#L320) | Start with the deferral state machine. Verify the OS signals and notification queue hooks. |
| Build a native Android app with background transfers. | **Source**<br>Transfer service [`android/app/src/main/java/com/misterdownloadmanager/android/Transfers.kt:205`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/android/app/src/main/java/com/misterdownloadmanager/android/Transfers.kt#L205)<br>[`android/`](https://github.com/anefzaoui/misterdownloadmanager/tree/1783656c2da093d0f402bed3969c61a1152c1b0f/android)<br>[`crates/android/`](https://github.com/anefzaoui/misterdownloadmanager/tree/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/android)<br>[`.github/workflows/android.yml`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/.github/workflows/android.yml)<br>[Android UI patch](https://github.com/anefzaoui/misterdownloadmanager/commit/3e4709e)<br>**Tests**<br>Background download [`tools/android/smoke.sh:458`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/tools/android/smoke.sh#L458)<br>Android scheduling [`android/app/src/test/java/com/misterdownloadmanager/android/AlarmsTest.kt:25`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/android/app/src/test/java/com/misterdownloadmanager/android/AlarmsTest.kt#L25) | Port the Android target, Rust bridge, UI, background service, and build workflow together. |
| Build Windows x86 and Windows 7 SP1 editions. | **Source**<br>[`.github/workflows/release.yml:198`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/.github/workflows/release.yml#L198)<br>[`.github/workflows/win7-toolchain.yml`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/.github/workflows/win7-toolchain.yml)<br>[`crates/tools/src/win7.rs:110`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/crates/tools/src/win7.rs#L110)<br>Windows 7 targets [`.github/workflows/release.yml:390`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/.github/workflows/release.yml#L390)<br>[Windows 7 patch](https://github.com/anefzaoui/misterdownloadmanager/commit/c48053e)<br>**Tests**<br>Windows 7 imports [`tools/win7/test_imports.py:86`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/tools/win7/test_imports.py#L86)<br>Binary architecture [`tools/installer/smoke.py:33`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/tools/installer/smoke.py#L33)<br>release smoke test [`.github/workflows/release.yml:302`](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/.github/workflows/release.yml#L302) | Reuse target and packaging configuration with the renderer, compatibility, and updater changes. |

## How to reuse the code

1. Use the pinned source links for the reviewed implementation. Open the patch to find dependency changes, call sites, and tests.
2. Copy self-contained modules with their tests where types and licenses match. Adapt feature changes that span the engine, app, IPC, or platform layers to SDL’s versions and interfaces.
3. Record the upstream commit and imported paths in the port commit or PR. Run the imported regression tests and SDL tests for the touched crates.

```powershell
git -C .tmp/mdm-ref fetch origin tag v0.6.1
git -C .tmp/mdm-ref rev-parse "v0.6.1^{commit}"
git -C .tmp/mdm-ref show "1783656c2da093d0f402bed3969c61a1152c1b0f:crates/engine/src/disk.rs"
```

SDL credits MDM as its upstream. Both manifests declare GPL-3.0-or-later. Preserve applicable copyright and license notices, mark modified files with the change date, and meet Corresponding Source requirements when distributing binaries. Check file-level terms for bundled third-party material. [SDL attribution](../ATTRIBUTION.md#upstream-acknowledgement) · [SDL manifest](../Cargo.toml#L10) · [MDM manifest](https://github.com/anefzaoui/misterdownloadmanager/blob/1783656c2da093d0f402bed3969c61a1152c1b0f/Cargo.toml) · [GPLv3 sections 4–6](https://www.gnu.org/licenses/gpl-3.0.en.html#section4)

The unported entries are based on static source review.
