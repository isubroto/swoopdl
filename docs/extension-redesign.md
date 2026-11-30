# Swoopdl extension redesign

[Open the interactive preview](extension-redesign-preview.html). It uses sample data and can be opened directly in a browser. Change the scenario or appearance to inspect each state. Actions are simulated.

## How it works today

| Layer | What happens |
| --- | --- |
| [Toolbar popup](../extension/popup.js#L27) | Asks the background script for connection and capture state. Controls capture, destination, site exclusions, browser proxy settings, and media actions. |
| [Background script](../extension/background.js#L1262) | Checks download rules, including file type, site exclusions, minimum size, and pause state. Offers eligible downloads to Swoopdl with the available request context. The browser keeps the download when Swoopdl declines it. |
| [Page and video scripts](../extension/page.js) | Alt-click leaves a link to the browser. Safari also uses page clicks for eligible downloads because its extension lacks the downloads API. The [video script](../extension/video.js) adds an in-page media control. |
| [Native helper](../crates/nmhost/src/main.rs) | Bridges Chromium and Firefox native messages to the desktop app. Safari uses a [native relay](../tools/safari/SafariWebExtensionHandler.swift). |
| [Remote destination](../extension/background.js#L121) | Pairs over HTTPS using a device code. Remote downloads get the URL. Browser cookies stay out of the remote request. |

The right-click menus offer individual links, selected links, all page links, and a Site Grabber import. The popup also lists media detected in the active tab, which is separate from automatic download capture.

## Proposed popup

- **Connection at the top.** Show the active destination when connected. Give setup and update states a matching help action and a retry.
- **Capture as a separate switch.** Pausing capture leaves the connection intact. Show the reason when a recent download stayed in the browser.
- **Media in the main view.** Show individual items with format and known details. Keep an explicit Send action and a useful empty state.
- **Destination and site settings under one disclosure.** Keep pairing errors beside their fields. Put proxy permission, media naming, and site exclusions here. Use a short footer for Open Swoopdl, Options, and Help.

The preview uses the UI/UX Pro Max guidance for visible focus, semantic colors, compact spacing, and actionable errors. Its layout follows a toolbar utility instead of the marketing layouts returned by the design-system search. It uses system fonts and the existing icon.

## Implementation handoff

Start with the toolbar popup. Then align the setup help and in-page media panel with the approved design. Keep download detection, native messaging, and browser permissions as they are. Adapt the popup to its existing message contract and translation catalogs, including RTL. Treat Retry as a state refresh, and check capability differences for proxy and download capture across Chromium, Firefox, and Safari. Verify connected, paused, disconnected, update, remote, declined, and media states before packaging.
