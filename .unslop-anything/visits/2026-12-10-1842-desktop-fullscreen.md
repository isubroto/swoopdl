# Swoopdl desktop and fullscreen video controls

**Verdict.** The review found visible truncation in routine desktop tasks and an overlap at large scale. Fullscreen playback now clears the download overlay while the pointer is idle.

**Scope.** Rust desktop on Windows, with the default Fluent theme, the Windows 11-inspired Win theme, and the macOS-inspired Mac theme. The browser review covered the fullscreen video overlay.

**Desktop evidence.** The Windows harness took 63 light and 45 dark baseline captures. It opened the main window, Add URL, Batch Download, both Progress views, scheduler, speed limiter, Settings pages, language picker, file information, RSS, grabbers, torrent settings, Find, About, and Helpers. The focused verification included 36 post-change captures at normal scale and 21 at 200% on a simulated 1280 × 800 display. Additional captures cover the Fluent Settings footer correction at 200%.

- [Toolbar](../../crates/app/src/chrome.rs) prioritizes the Add URL label and uses accessible icon buttons when the other labels cannot fit.
- [Download list](../../crates/app/src/list.rs) reserves more default space for Status. [Workspace header](../../crates/app/src/app.rs) uses the theme heading size and omits the subtitle when space is limited.
- [Batch Download](../../crates/app/src/batch.rs) grows with wrapped instructions and leaves explicit gaps between labels and fields.
- [Speed Limiter](../../crates/app/src/dialogs.rs) reflows the note and reserves separate space for the combined-limit label, field and unit.
- [Settings](../../crates/app/src/options.rs) keeps its footer note away from Help and OK on narrow screens.
- [Mac theme](../../crates/app/assets/themes/mac.toml) uses modern dialogs and explicit dialog font sizes with the existing platform font families.
- [Browser overlay](../../extension/video.js) hides after 2.6 seconds of fullscreen pointer inactivity. Pointer movement reveals it again. Menus, drag and keyboard focus keep the active controls available.

**Coverage limits.** This was a representative screen audit and source inspection. It did not enumerate every conditional widget and dialog state. Mac rendering was captured on Windows, so native macOS font and window chrome need a Mac test. The Unslop Anything detector and wiring recorder do not parse Rust. Performance was not profiled.
