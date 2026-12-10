# SDL desktop UI coverage follow-up

The earlier [desktop audit](2026-12-10-1842-desktop-fullscreen.md) sampled common screens. It cannot establish that every component and conditional state is complete.

## Fixes

- The Settings sidebar now reserves room for its vertical scrollbar. At 200% the sidebar no longer needs horizontal scrolling just to expose the ends of its rows. Long navigation titles retain tooltips. [Settings layout](../../crates/app/src/options.rs)
- Mac Settings now uses the spacious forms throughout. The dark Accounts view previously let the credential-storage note touch the action row. The modern forms give it its own body area while retaining the Mac theme's control styles. [Mac preset](../../crates/app/assets/themes/mac.toml)
- The shared multiline editor reports its visible bounds to Windows accessibility APIs. The long File types editor previously reported a rectangle extending across the Default buttons and the next field. [Multiline painter](../../crates/app/src/winui.rs)

## Coverage

- Confirmed Fluent is the factory default. Win uses the Windows 11-inspired theme and prefers Segoe UI Variable where available. Mac uses its macOS-inspired theme and the platform font loader on macOS. Retained the existing fonts.
- On Windows, captured nine dark Settings and Progress views per theme and exported their UI Automation rectangles. This covered 534 control instances across Fluent, Win, and Mac.
- Inspected the Fluent Settings navigation at 200% with a simulated 1280 × 800 display. The settings body still scrolls to reach controls on smaller viewports.
- Native macOS window chrome and font rendering, exhaustive dialog states, exhaustive keyboard and screen-reader interactions, and performance remain unverified. The Unslop Anything code detector and wiring recorder do not support Rust.

## Verification

402 desktop tests passed and four were ignored. The final Mac pass captured seven Settings pages on Windows. UI Automation confirmed that both File types editors have names and their bounds stop before the adjacent Default buttons.
