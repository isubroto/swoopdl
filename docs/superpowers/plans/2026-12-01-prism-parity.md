# Swoopdl improvements from the Prism comparison

**Goal** — Improve installation, video downloads, queue controls, and transfer visibility where the benefit is clear.

**Approach** — Ship small changes through existing Swoopdl entry points. Run separate benchmarks for video acceleration and mirror striping before enabling either.

## Implementation and verification

- Browser packages can bundle an externally signed Firefox XPI. Local packaging and extension checks passed. Mozilla signing and restart and upgrade checks with its XPI remain pending.
- Video chapter settings persist on queued jobs. SponsorBlock is opt-in. A failed lookup triggers one retry with original chapters. Real yt-dlp and FFmpeg output retained chapter and subtitle streams, and the Swoopdl job test covered the retry.
- Queue caps share one file-transfer budget across workers and update on moves and edits. Older queues default to unlimited. Engine tests cover independent queues, byte accounting, and release from an in-flight throttle wait.
- The release workflow targets one experimental Apple Silicon DMG. Hardware verification remains pending.
- Fluent progress has a speed chart and a compact mode for the current transfer. Windows captures exercised light and dark full views and compact mode at 100% and 150% interface scaling. Dedicated keyboard and native high-DPI acceptance remain pending.
- The [video harness](../../../tools/bench/video_segments.py) measured 10.591 s versus 2.286 s median on throttled loopback HTTP and 1.834 s versus 1.305 s on unrestricted loopback. Both produced matching streams. The harness also exercises a rejected expired URL, a fresh yt-dlp fallback, and cancellation. The desktop download path still uses yt-dlp. Browser sessions, live routing, and resume across the accelerated path need app-level verification before adoption.
- The [mirror prototype](../../../tools/bench/mirrors.py) recovered from a cut after 25% and checked the final SHA-256. Striping saved about one third of elapsed time on independent simulated links and about 5% on a shared bottleneck. The desktop engine still uses one source URL per request.

## 1. Browser extensions · zero publishing budget

- [ ] Keep the installer-bundled Chromium extension and make the manual setup steps easy to find.
- [ ] Prepare the Firefox bundle for Mozilla signing. Use an unlisted signed XPI with the installer or release assets. Signing requires a Mozilla Add-ons account and submission. [Mozilla signing guide](https://extensionworkshop.com/documentation/publish/signing-and-distribution-overview/)
- [ ] Verify the signed extension stays installed after standard Firefox restarts and still connects to the native host. Check the upgrade path using the same add-on ID.
- [x] Defer Chrome Web Store publishing while the developer registration fee is outside budget. [Chrome registration](https://developer.chrome.com/docs/webstore/register)

## 2. Video options · build first

- [x] Thread an optional chapter setting from `crates/app/src/videodlg.rs` into `VideoJob` in `crates/tools/src/video.rs`. Use the existing yt-dlp path and show the option for supported outputs when FFmpeg is available.
- [x] Add an opt-in SponsorBlock chapter marker through the same path. Keep SponsorBlock off by default. Cutting segments stays outside this release because it changes the saved video and its timeline. [yt-dlp options](https://github.com/yt-dlp/yt-dlp#sponsorblock-options)
- [x] Check chapter markers in an actual output. Verify subtitle embedding still works and a failed SponsorBlock lookup still leaves a playable video.

## 3. Queue bandwidth · build first

- [x] Add an optional combined speed cap to `Queue` in `crates/app/src/queue.rs`. Existing queues load with unlimited bandwidth at the queue level.
- [x] Share one limiter across transfers in each queue. Compose it with existing per-file and global caps. Enforce membership changes and label transfer types accurately if their backend cannot share the limiter.
- [x] Test two downloads sharing one queue cap, an independent queue, a live cap change, and an existing queue loaded from disk.

## 4. macOS · Apple Silicon only

- [x] Target `aarch64-apple-darwin` in `tools/installer/build-macos.sh`. Update `.github/workflows/release.yml` and the install guide to list one DMG.
- [ ] Keep the experimental label until a real Apple Silicon Mac passes launch, download, pause and resume, plus bundled browser setup checks.

## 5. Transfer views · redesign the progress window

- [x] Prototype a Swoopdl progress window with speed and ETA at the top, a 60-second speed chart, and the existing file map and connection details.
- [ ] Check light and dark themes, keyboard navigation, high DPI, and the smallest supported window. Add a compact active-download view after the full progress layout works.

## 6. Video acceleration · benchmark gate

- [ ] Use the existing segmented engine for eligible direct HTTP video and audio streams resolved by yt-dlp. Mux locally and retain yt-dlp fallback. Start with range-capable, non-DRM sources. Preserve proxy routing and session handling.
- [x] Compare end-to-end time, including muxing, with the current path on the same host, formats, and network. Include restricted and unrestricted connections, an expired URL, cancellation, and fallback.
- [ ] Adopt if the prototype is at least 15% faster in median elapsed time on the throttled test and preserves playable output, routing, and fallback behavior. Revisit native HLS/DASH after this benchmark.

## 7. Mirrors · recovery first, speed second

- [x] Prototype sequential fallback for explicitly configured mirrors. Require a trusted content digest before combining bytes across endpoints. Restart from zero when identity cannot be established. Never forward one origin's credentials to another.
- [x] Require correct output after the primary fails mid-transfer. Compare optional mirror striping with the fastest single mirror using the same file and network. Ship striping only with a repeatable speed gain and successful checksum verification.
