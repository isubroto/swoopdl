# Swoopdl Changelog

## Unreleased

- Open local `.spotdl` catalogs and sync snapshots offline. Export playlists with durations and album artists, record exported URLs with `--archive`, and compare Spotify snapshots with `music sync`.

- Preview public Spotify metadata without a token. Public lists can be partial. Set `SDL_SPOTIFY_TOKEN` for paginated API access.
- Read local provider metadata with `music inspect` and extract text from supplied HTML or LRC files with `music lyrics`. See [Spotify metadata](docs/spotify.md).

This log records Swoopdl application development releases. During pre-1.0 development, patch releases can include new features and fixes. A release candidate is not considered Windows-qualified until its Windows tests pass.

## [0.3.0] — Mini mode and download previews

- Automatic download dialogs can wait during fullscreen use, Windows presentations and screen lock. Downloads continue. Pending dialogs appear in order when you return. Turn this off under **Options → Downloads**. Windows uses shell and session signals. Linux uses X11 fullscreen state and logind when available.

- Choose **Tasks → Mini mode** to hide the main window and watch active downloads in a resizable list. Pause, resume or cancel individual transfers. Cancel keeps partial files and download history. The window remembers its size and **Stay on top** setting. Closing it restores the hidden main window. On Wayland the main window minimizes.

- View now has a Preview pane for the selected download. See file details and finished image thumbnails. Play a temporary sample of a running file or native HLS/DASH transfer in your default player. Play again for newer data. Samples use up to 128 MiB of temporary space and include only the first track of split streams.

- Firefox now keeps downloads below your minimum size when the server sends `Content-Encoding: identity` and reports the file size.

- **Download video** shows how many videos were listed and yt-dlp’s last warning when a playlist ends early, even on a successful exit. You can keep your selections and load more.

- Keep sharing now checks completed torrents before contacting peers. Missing or changed files stop sharing until you choose Resume.

- MCP assistants can open **Download video** for any HTTP or HTTPS page with `download_video`. Choose quality in the desktop app.
- Add URL recognizes TikTok short links and Facebook shared reels and videos.

- Choose **Subtitles only** in Download video or the browser video menu to save captions without downloading the video. Pick a language or let Swoopdl use your existing subtitle choice, then the app language, the video's language, or the first available track.

- Before starting or resuming a download of known size, Swoopdl checks how much space active downloads still need on the same drive. The disk space warning includes those bytes and a single 128 MiB safety margin.

- Right-click a torrent and choose **Torrent → Share limits** to set its own ratio, sharing time or idle time. The first limit reached stops sharing, removes the entry, or removes the entry and verified files created by SwoopDL. File removal requires confirmation when you select it.

- Link Grabber now imports FTP folders and HTTP directory indexes. Choose the subfolder depth, review files by folder, then queue or start the selection.

### Added

- Download statistics now show failures, unfinished removals, average speed and the share of outcomes that finished. View totals by day, host or category. Private downloads stay excluded. You can stop recording or clear the totals separately.

- Parallel downloads now split the part expected to finish last and give faster connections more work. Turn off **Balance by speed** in Connection settings to split the largest remaining part equally.

- Added experimental Mega-Debrid and TorBox accounts under **Options → Accounts**. Both unlock supported file-host links. TorBox also accepts magnets and torrents. Verified with local provider simulations and real file transfers. Paid accounts remain unverified.

- Review plain and encrypted Click’n’Load 2 packages in Link Grabber. Enable **Options → Archives and Link grabber → Accept Click'n'Load from web pages**. Allow or block each site. Links stay unchecked until you add them.

- Accept aria2 clients over HTTP and WebSocket at `/jsonrpc`. Enable **Options → Remote control → aria2 RPC** or start with `--headless --aria2 on`. The server requires a secret and defaults to loopback on port 6800.

- Send a download to another Swoopdl computer on the local network. Enable Remote on the receiver, choose **Pair a device**, then use **Send to device** on the sender. Unfinished HTTP downloads share a link, torrents share a magnet, and finished files transfer in resumable chunks with SHA-256 verification. Cookies and request headers require opt-in.

- Torrent settings can prefer, require or disable MSE/PE peer encryption. HTTP and HTTPS web seeds can supply verified pieces from torrent files and magnet links. The Peers tab shows encrypted connections and web seed activity.

- In **Torrent settings**, choose a folder to watch for `.torrent` files. Review each torrent before adding it or enable automatic starts for a trusted folder. Clear the path to stop watching. SwoopDL leaves the original files in place.

- Set Normal, High, or Maximum priority for individual torrent files or entire folders. Change priorities during a download from **Torrent files**. Uncheck files to skip them.

- HTTP and HTTPS downloads now support ordered site rules for request headers, User-Agent, connections and proxy selection. Open Options > Connection > Site rules. The CLI reads saved rules on start and resume. Explicit CLI arguments take precedence.
- Open File Properties > Connection on a stopped download to override those fields. Changing headers on a partial download requires a strong ETag or checksum. Keep secrets out of these plain-text fields.

- Select several files in **Download File Info → Preview** for a remote ZIP. Download now or queue them as one job. Resume verifies saved files and restarts the interrupted entry. Existing files with conflicting contents stay untouched.

- Stopped HTTP downloads now have a **Renew expired links from the Referer page** option in Properties. Enter the original page in Referer and resume. If a range request fails because the link expired, SwoopDL checks that page for a replacement on the file's original origin. Renewal requires a matching size and a strong ETag or a trusted SHA-256 or SHA-512 checksum.
- Download parts of one HTTP(S) file from several verified mirrors at once. Add mirrors in Properties or import a Metalink with a trusted SHA-256 or SHA-512 checksum. Turn off parallel downloads in Properties to use mirrors only for failover.
- Export and import MDM v1 `.mdmpart` files for supported direct downloads. MDM packages are unencrypted. Swoopdl discards embedded MDM sign-ins.
- Protect direct `.sdlpart` packages with a passphrase. Private downloads require encryption. Cookies and supported request headers require opt-in on both computers and stay out of saved history.
- Move stopped BitTorrent v1 downloads with their file selection and verified pieces. Import creates a new folder. Torrent packages are unencrypted and may contain private tracker links.
- Move an unfinished download between Swoopdl installations with **Tasks → Export/Import → Unfinished download**. Stop the download first. The `.sdlpart` package carries saved ranges and resume state. Import checks SHA-256, requires an unused destination, and leaves the download stopped for review. Keep packages private because links may grant access.
- Export and restore the download list using **Tasks → Export/Import → Download list backup**. The JSON backup includes non-private download entries, queue membership, and custom categories. Restore merges into the current list and leaves unfinished downloads stopped. Keep download files and partial transfer data separately.
- Verify completed ZIP, 7z, and RAR downloads up to 4 GiB before automatic extraction. Right-click a completed archive and choose **Verify archive** to check it manually, including larger files. 7z and RAR verification requires 7-Zip.
- Repair eligible single-file HTTP(S) ZIP downloads by refetching damaged entry ranges, with retries for transient HTTP failures. Swoopdl replaces the original only after the staged copy passes verification. Use **Cancel archive operation** to stop verification or repair from the download list.
- ZIP verification checks entry boundaries and expanded sizes as well as CRCs. Archives with overlapping entries are reported as damaged.
- Paste an arXiv article or PDF link into **Add URL** to save the PDF, source archive, or BibTeX citation. Choose which files to download now or queue in one folder.
- Save Bilibili danmaku as a separate XML file beside a full video when lookup finds timed comments for that video or part.

- Choose one listed audio rendition, keep all listed renditions, or save without audio independently of video quality for on-demand HLS, DASH, and Smooth Streaming manifests with separate tracks. FFmpeg joins selected audio and video into MKV.
- Download and resume unencrypted on-demand Microsoft Smooth Streaming (MSS) with H.264 video or AAC audio. Swoopdl reuses completed fragments and uses FFmpeg to join video and audio into MP4 without re-encoding.
- Send supported MSS streams from the browser extension's media list or player menu. The media list shows available video heights, duration, and live or protected status.

### Fixed

- With no network adapter selected, No proxy/socks now prevents yt-dlp and gallery-dl from using proxies inherited from the parent environment.

- Automatic extraction now handles a second archive downloaded to the same path after the first was extracted and deleted.

- Starting playlist, batch, or Link Grabber downloads now keeps manually paused jobs paused. Start Queue still resumes them.

- Swoopdl restores downloads when an older version resets the list, keeps downloads added during the downgrade, and reports how many entries returned. Recovery uses a local snapshot or a recent list set aside by the older version.

- Resuming an adaptive download reuses completed fragments when yt-dlp rotates its default user agent.

## [0.2.3] — Live recording and Windows installer fix

### Added

- Native ARM64 packages for Windows 11 on Arm (installer, portable ZIP, and plain ZIP) and ARM64 Linux (AppImage, DEB, RPM, and tar.gz). The download page and in-app updater match the package to the device architecture.
- Record supported unencrypted live HLS streams to MKV with FFmpeg, including direct `.m3u8` links that carry both video and audio. Set a time limit, playlist refresh interval, and initial segment count. Use **Stop and save** to finish early or **Resume** to retry finalizing captured segments.
- Close the live recording progress window while capture continues. Uncheck **Advanced** to use the default playlist refresh interval and initial segment count.
- Record audio-only and video-only live HLS playlists with the same MKV recording controls available for combined streams.
- Record live DASH, supported direct HTTP(S) streams, and HLS with separate video and audio renditions to MKV. The recorder can also read HLS byte-range playlists with default playlist settings.

### Fixed

- Fixed a Windows installer issue that caused WinGet to offer the wrong update for Swoopdl.

## [0.2.2] — eD2k and GitHub mirrors

### Added

- Download and resume `ed2k://` file links from the desktop app and `swoopdl-cli` using Kelpie.
- Manage Kelpie, eD2k server lists, and Kad in **Options → Connection → eD2k settings**. View connection status and configure listen ports, port mapping, and upload limits.
- Seed completed eD2k downloads automatically with optional time and ratio limits, or start seeding from the download list.
- Open `thunder://`, `flashget://`, and `qqdl://` links through the enclosed download address.
- Start GitHub release asset, raw file, and source archive downloads from the first ready configured HTTPS mirror, and verify the file against a trusted SHA-256 or SHA-512 checksum.
- Submit the Windows installer to WinGet as `SubrotoSaha.sdl` after a successful GitHub release.
- Show packages from the latest stable GitHub release on the website and highlight a compatible installer when the browser exposes device details.
- Add browser capture defaults for more file types, including CSV, TSV, DOCM, FLV, and subtitle files.
- Capture browser downloads of any type by default, including files without an extension.
- Resize download progress windows, with wider charts and tables, more visible rows, and aligned controls.
- Send magnets and torrent files to a running qBittorrent Web UI from **Add torrent**.P

### Fixed

- Preserve server-provided attachment filenames in Chromium. Use the final URL or a specific content type when a download arrives without an extension.
- Apply file-type edits to the next browser download after saving Options.

## [0.2.1] — Native HLS and DASH downloads

### Added

- Resume eligible on-demand HLS and DASH downloads and separate video and audio tracks with the HTTP engine. Remux the completed tracks with ffmpeg.
- Save a selected time range from a video or remove sponsor segments reported by SponsorBlock.
- Save creator profiles that check for new posts, filter them by text, and download each match once.
- Use **View → Compact workspace** to hide the Categories pane and **View → Compact rows** to fit more downloads in either layout. Swoopdl remembers both choices.
- Open **View → Download statistics** to see completed-download counts and byte totals by day, source host, and category. Totals survive restarts and removal of completed rows.
- Use **Tasks → Back up settings** and **Tasks → Restore settings** to move preferences and queue definitions between installations. Saved credentials, download history, and queue membership stay on each device.
- Configure a malware scanner under **Options → Downloads → Virus checking settings**. Scan results appear in download history and the completion dialog.
- Use **Preview** in Download File Info to list a remote ZIP and save individual files with HTTP byte ranges.
- Import browser **Copy as cURL** commands for HTTP and HTTPS GET downloads from **Tasks → Import cURL**. Right-click an eligible download and choose **Copy as cURL** to export a Bash-compatible command.
- Set per-host defaults for download folders, queues, speed limits, connection counts, retries, and proxies in **Options → Connection → Per-host download profiles**. Profiles support exact hostnames and wildcard domains.

## [0.2.0] — HTTP mirror failover

### Added

- Add HTTP(S) fallback URLs in File Properties. Set a trusted SHA-256 or SHA-512 hash in **Verify checksum** to enable them.
- Try mirrors in order after the primary source fails. Verify each replacement before saving it and keep the primary's partial download if failover fails.
- Import Metalink files from Tasks or by dropping them onto the download list. The preview keeps filenames, sizes, checksums, and mirror order.
- Use the segmented HTTP engine for eligible direct video and audio transfers selected by yt-dlp. Fall back to yt-dlp when needed.

## [0.1.9] — Browser integration and download refinements

### Added

- Embed video chapters and optionally mark sponsor segments with SponsorBlock. If SponsorBlock is unavailable, save the video with its original chapters.
- Cap combined file-transfer bandwidth per queue in Scheduler.
- Show transfer speed, ETA, and a 60-second speed chart in Fluent progress windows. Switch to a compact view for the same download.
- Accept a Mozilla-signed Firefox extension when building release bundles.

- Bundle unpacked extensions for Chromium, Firefox, and Safari with the desktop installation. Build a signed offline Chromium CRX when the project key is available and embed the Safari extension in the macOS app.
- Let Locate Swoopdl open a native folder picker on Windows and Linux and register the selected installation with the browser.
- Hugging Face model and dataset search, repository browsing, GGUF quantization and shard selection, gated-access tokens, HTTPS mirrors, SHA-256 verification, and LM Studio folder support.
- Show **Download with Swoopdl** on pointer hover or keyboard focus. Hide it when the pointer leaves or rests, while keeping the menu available during interaction.
- Match the in-player download control, options menu, and media cards to Swoopdl's Fluent palette. The website's theme selects the light or dark variant.

### Fixed

- Keep the Windows browser repair launcher available when the selected installation folder moves. Show Locate Swoopdl in the Windows and Linux popup when the local connection fails.
- Stage packed and unpacked browser extensions beside the completed Windows, Linux, and macOS binaries. Package the staged files in the installer and archive releases.
- Restore the connection map in Fluent and give connection numbers room for multiple digits. Style the map for Fluent, Mac, and Win.
- Offer browser downloads after refreshing recently changed capture settings, and flag stale Chromium native messaging registration in the desktop integration test.
- Keep downloads that advertise `Accept-Ranges: none` on the original request, avoiding redundant range attempts.
- Keep video stream handoff scoped to the active frame and document so a previous player cannot supply its manifest.
- Keep manual video buttons available when automatic browser capture is off, including on portrait and embedded players.
- Find the installed native messaging host from the offline extension bundle on Windows, macOS, and Linux. On Windows, keep per-user manifests writable when the app is in Program Files.

### Changed

- Build the experimental macOS disk image for Apple Silicon.

- List detected files and streams in the player menu with available resolutions and sizes. Select a file to download it or a stream to open the quality picker.
- Assign a new ID to the unpacked Chromium extension and update native messaging registration.
- Set the workspace, desktop application, and packaged extensions to 0.1.9.

## [0.1.8] — Hugging Face and Site Grabber file exploration

### Added

- An explicit GitHub default-branch repository ZIP action for projects whose HTML folder pages cannot be crawled.
- Separate Files and Offline website workflows, with bounded metadata-only exploration, durable checked candidates, source-folder results, and selected-file queue handoff.
- Guarded normal-engine jobs with isolated persistence, duplicate dispatch recovery, fresh robots checks, checked DNS/redirects/routing, and origin-scoped session context.
- Flat, original-subfolder, and category layouts with safe names and non-destructive collisions; stopped-project editing and distinct schedule actions.
- Explicit import of browser-rendered links, in-memory browser sessions, and HLS/DASH handoff to existing media tools.

### Fixed

- Classify linked media before applying page depth or file filters; detect HTML disguised as video and cap ignored-Range metadata responses.
- Include nested native UI modules when extracting translatable English strings.
- Explain genuine robots exclusions with the blocked site's policy URL and a supported download alternative for GitHub repositories.

### Changed

- Rework the file explorer as a classic desktop dialog with all four setup steps, a compact results table, and fixed navigation and download controls.
- Use the active theme's surfaces and control styling in Site Grabber, including Classic, Fluent, Win, and custom themes.
- Set all workspace packages and application version resources to 0.1.8.

## [0.1.7] — Site Grabber recovery and routing (release candidate)

### Fixed

- Accept verified DIRECT routes selected through system proxy settings and recheck routing on every Site Grabber redirect.
- Resolve Windows automatic discovery instead of rejecting its enabled flag; retain configured proxy fallback when no WPAD file exists.
- Keep native proxy discovery off the async thread and enforce the crawl deadline so pause and cancellation stay responsive.
- Distinguish robots lookup failures from real exclusions, retain failed URLs for retry, and preserve actionable sanitized causes in capture events and reports.
- Create a dedicated project subfolder by default when selecting a base folder, including drive roots.
- Show the final capture path and check destination conflicts before leaving the save-location step and before saving metadata.
- Let projects with no captured data change destination without losing their capture settings.
- Show failed starts and capture failures as Failed, retain their cause after reopening, and suspend schedules until manual retry.
- Show template-specific file guidance and retain explicit per-file and run budgets for large videos.

### Changed

- Set all workspace packages and application version resources to 0.1.7.

## [0.1.6] — Site Grabber projects and setup wizard (release candidate)

### Added

- Added **Tasks → Site Grabber** for saved static HTML/CSS website captures, while retaining Link Grabber for individual download links.
- Added scoped crawling, robots rules, depth and URL ceilings, decoded-byte budgets, retries, and durable pause/resume.
- Added offline copies with rewritten local links, immutable raw bodies, separate published generations, and sanitized capture reports.
- Added conditional synchronization, application-open schedules, and optional memory-only or verified system-vault credentials.
- Added a themed four-step setup wizard with image, audio, video, document, and offline-site templates, folder browsing, exploration rules, and file filters.

### Fixed

- Enforced checked DNS and redirect policies, origin-scoped credentials, safe output paths, and decoded-body accounting.
- Disabled active scripts and forms in offline copies and preserved earlier published copies during interrupted updates.

### Validation

- Recorded Windows tests, offline browser checks, bounded-frontier measurements, and remaining platform acceptance in [Site Grabber verification](docs/site-grabber-verification.md).
- JavaScript rendering, app-closed scheduling, and proxy-based captures remain unsupported. Destination validation and recovery improvements are recorded under **0.1.7**.

## [0.1.5] — Fluent download-dialog refinement (release candidate)

### Fixed

- Separated progress-window navigation tabs from the download status content, progress meter, and action row to prevent overlapping controls.
- Improved Add URL, Download Complete, and Download File Info alignment, visual hierarchy, field sizes, and footer spacing.
- Preserved Classic layout geometry and existing download actions, keyboard shortcuts, and state handling.

### Changed

- Improved Fluent-only dialog headers, icon tiles, typography, and button emphasis.
- Added layout geometry checks and a guarded, reversible source upgrade.

## [0.1.4] — Fluent UX unification

- Introduced a consistent Fluent dialog presentation and typography hierarchy.
- Updated Add URL, Download Complete, File Info, and download-progress presentation.
- Coordinated presentation shells for torrent, video, batch, link-grabber, RSS, and speed-limiter dialogs.

## [0.1.3] — Fluent Settings reflow

- Expanded and aligned controls across Configuration pages while retaining their settings behavior.
- Improved navigation, content spacing, and form readability.

## [0.1.2] — Fluent component consistency

- Introduced consistent Settings surfaces, spacing, and controls.
- Updated download-related Settings and keyboard interaction.

## [0.1.1] — Theme and installer fixes

- Refined Swoopdl Fluent and Aqua presentation and improved menu spacing.
- Made Fluent the default for new profiles and displayed the classic theme as **IDM Classic**.
- Removed obsolete choices from the built-in theme selector while keeping compatibility with existing user themes.
- Corrected installation and upgrade validation issues.

## [0.1.0] — Initial release

- Initial Swoopdl desktop download manager release.
- Download management, categories, queues, scheduling, progress tracking, and file actions.
- Torrent, video, browser-integration, and configurable download options.
- Cross-platform Rust desktop application foundation.
