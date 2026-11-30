# Hugging Face and Site Grabber UI Implementation Plan

> **For agentic workers:** Use executing-plans inline in the existing checkout. Preserve existing user changes and CI workflows. No commits or publication. The original 0.1.7 version constraint was superseded by the user's explicit 0.1.8 follow-up; the evidence below records the original run.

## Design

Add a native Hugging Face browser under Tasks. Search models or datasets, open repository links and revisions, inspect file sizes and published LFS SHA-256 hashes, select one GGUF variant (including its shards), and queue checked files through the existing download engine. Preserve repository-relative paths. Pin downloads to the resolved commit so a moving branch cannot change files after inspection. Support HTTPS mirrors and `HF_ENDPOINT`, session tokens and local Hugging Face credentials scoped to the selected origin, and LM Studio's publisher/repository folder layout. Never persist tokens in download records or forward them across origins. Existing engine verification handles published hashes; files without SHA-256 are clearly identified.

Redesign Site Grabber's Files workspace using existing Fluent tokens and native controls. Use clear mode navigation, numbered wizard progress, a compact project header and summary cards, a narrower source pane, a striped virtualized file table, and grouped selection/download controls. Preserve guarded jobs, separate scan and transfer lifecycles, and offline website behavior.

UI/UX Pro Max's initial design-system result suggested a marketing landing page, so that pattern is rejected. Apply its relevant native/system-control, single-primary-action, visible-label, status-feedback, table-overflow, and virtualized-list guidance to the app's established native design system.

## Tasks and proof

- [x] Add Hub domain/parser/API code with bounded requests, endpoint/path validation, revision pinning, GGUF grouping, and safe destinations. Test malformed links, traversal, shard groups, dataset selection, API failures, token boundaries, and SHA-256 parsing using local fixtures.
- [x] Add native browser and normal-queue integration. Persist only nonsecret preferences and immutable job metadata. Resolve credentials at start/resume; enforce original endpoint and checksum. Test persistence and selection/enqueue behavior.
- [x] Redesign Files workspace and wizard without changing crawler semantics. Check native previews, keyboard labels, both theme modes, and small-screen scrolling.
- [x] Run formatting, translation extraction/checks, focused tests, strict Clippy, and applicable CI gates sequentially with one Cargo build job. Build a review binary and document evidence.

## Reference

Behavior reference: Prism Download Manager, MIT, commit `714406edd97159b9407f4f9addbbd1d16bceda07`, `crates/prism-core/src/huggingface.rs`. Adapt the feature concepts to Swoopdl; do not import Prism's Tauri/React UI or downloader.

## Completion evidence — 2026-11-29

The Hub domain layer lives in `crates/app/src/huggingface/hub.rs`; the native browser, scoped sessions and background message handling live in `crates/app/src/huggingface/mod.rs`. `app.rs` connects the Tasks menu, ordinary queue, start/resume authorization, and app clock. `model.rs` and `settings.rs` add backward-compatible optional job metadata and nonsecret preferences. The only engine addition is a no-redirect metadata client using the existing route/proxy/DNS setup. The Files workspace redesign is in `site_grabber/results.rs`, with matching mode navigation in `site_grabber/view.rs`.

- Complete Windows workspace: **981 passed, 0 failed, 24 ignored**, 76 standard suites plus custom harnesses.
- Complete Linux workspace in WSL Ubuntu: **973 passed, 0 failed, 22 ignored**, 76 standard suites plus custom harnesses.
- A final lifecycle review found Hub messages needed polling in the existing app clock. After correcting that path, the current app harness passed **367 Windows** and **361 Linux** unit tests, with zero failures. The new regression checks credential readiness and exactly-once prepared-batch delivery without an open window.
- Current Windows Hub harness: **14 passed**, explicitly including the live public Hub smoke test. Model/dataset search, repository inspection, pinned file resolution and a small public configuration download through the real engine succeeded. No model weights or private-account changes were made.
- Final strict workspace Clippy passed on Windows and Linux. Formatting, catalog extraction check, reviewed translation preservation, and whitespace checks passed. Extension checks: 69 assertions, package/offline bundle verification, and five bundle tests passed.
- Native screenshots were reviewed in light/dark mode at 100% and at 150% interface scaling. Review corrected source-pane layout inheritance, wizard footer clipping, and Files-mode destination wording. The final binary shows the corrected wording and Save button.
- Review executable: `target/debug/swoopdl.exe`, version **0.1.7**. Local evidence, hashes and screenshots: `.superpowers/huggingface-2026-11-29/`. No commits, pushes, release publication, dependency changes, or CI YAML changes. macOS was not run on this Windows/WSL host.

See `docs/hugging-face.md` for usage, credential behavior, folder layout and explicit limits. Tokens entered in the browser are session-only; official local HF credentials can be read at startup.
