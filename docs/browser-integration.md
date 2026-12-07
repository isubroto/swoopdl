# Browser integration

[← Back to docs index](README.md)

The Swoopdl extension sends supported browser downloads to Swoopdl with their referrer, cookies, and User-Agent. Keep browser integration enabled in Swoopdl's Options and approve the extension in your browser.

The extension files are built from this repository and bundled with Windows, Linux, and macOS packages. Setup uses local files; it does not download an extension or open a browser store. It does not silently approve browser permissions or change browser policies.

The setup helpers detect Chrome, Edge, Brave, and Firefox. Chromium-family browsers that support **Load unpacked** can use the same Chromium folder manually. Browser forks and sandboxed packages may need additional native messaging support; see [connection troubleshooting](browser-help.md#linux-sandbox).

### Offline packages

- **Chromium:** Extract `sdl-chromium.zip` and use **Load unpacked** in Chrome, Edge, Brave, or another compatible Chromium browser. The ZIP and the unpacked directory share one stable extension ID. If upgrading an unpacked copy from 0.1.8, remove the old browser entry and load the 0.1.9 folder after updating Swoopdl.
- **Firefox:** Open the bundled `sdl-firefox.xpi` using the [Firefox steps](#firefox). A Mozilla-signed copy installs permanently. The unsigned development copy loads temporarily.
- **Safari:** `sdl-safari.zip` contains the web assets. The macOS app build packages them with the native relay in `Swoopdl.app`.
- **Combined:** `sdl-local.zip` contains the unpacked Chromium, Firefox, and Safari folders, browser archives, and setup scripts. After the native build finishes, each platform's packaging script stages those files and `sdl-local.zip` in the `extension` folder beside its release binaries. The Windows installer and ZIPs copy that folder beside `swoopdl.exe`. Linux installs it under `/usr/share/swoopdl`, and macOS includes it in `Swoopdl.app/Contents/Resources`. A build with the project signing key includes the Chromium CRX.

`tools/extension/pack.ps1 -CrxKey <private-key.pem> -ChromiumExe <browser-executable>` additionally builds `sdl-chromium.crx`. Use the project key corresponding to `extension/chromium-offline-public-key.txt`. Keep the private key outside the repository and pass it to other packaging machines through `SDL_CRX_KEY` with `SDL_CRX_BROWSER`. On the Windows build machine, packaging also checks `%LOCALAPPDATA%\Swoopdl\ExtensionSigning\offline-crx.pem`. The CRX uses a separate signing key and extension ID. Chrome's standard Windows and macOS installs use **Load unpacked** for local testing. The CRX is for supported packed-extension routes such as Linux.

If the toolbar says Swoopdl cannot connect, click **Locate Swoopdl…** on Windows or Linux. The repair launcher opens a folder picker and registers the native messaging helper from the selected installation. Approve the browser prompt if shown. Reopen the popup after setup to check the connection. The Windows installer and Linux .deb/.rpm install the launcher. For an older or unpacked Windows installation without it, run `./install-local.ps1 -InstallRepairLauncher` from the updated extension folder. This registers it only for the current Windows user and does not require reinstalling Swoopdl. For macOS, use the bundled setup helper to choose the folder.

## Set it up

There are two parts: register the bundled native messaging helper, then load the extension in your browser. Use the instructions for your platform below. Keep Swoopdl and its extension folder in the same permanent location after setup.

**Browser capture is off by default.** After setup, enable **Options → General → Use advanced browser integration** and tick the browsers to capture from. Swoopdl does not automatically show the extension installation window at startup in the current implementation.

![Swoopdl's development browser connection window](images/help/browser-offer.webp)
*Development connection window; use the bundled local setup helper for installation.*

### Windows

1. Run the Swoopdl installer and keep **Set up browser integration** selected.
2. On the final page, select **Set up the bundled browser extension**. You can run **Swoopdl Browser Setup** from the Start menu later.
3. The helper chooses an installed browser and shows the local extension path. Complete the Chromium or Firefox steps below.

For a per-user installation, the files are in `%LOCALAPPDATA%\Programs\Swoopdl\extension`. An all-users installation normally uses `C:\Program Files\Subroto Saha\Swoopdl\extension`.

To choose a browser explicitly, run the bundled helper from PowerShell:

```powershell
& "$env:LOCALAPPDATA\Programs\Swoopdl\extension\install-local.ps1" -Browser Edge
```

Supported choices are `Auto`, `Chrome`, `Edge`, `Brave`, `Firefox`, and `Both` (Chrome and Firefox).

The setup script looks beside the bundle, under `SubrotoSaha\sdl` in both Program Files folders, and in standard Swoopdl install locations. Use `-AppDir` to select a custom directory containing `swoopdl.exe` and `swoopdl-nmhost.exe`. Per-user native host manifests live under `%LOCALAPPDATA%\Swoopdl\NativeMessagingHosts` even when the app is in Program Files.

### Linux

For a .deb or .rpm installation, choose **Swoopdl Browser Setup** from the applications menu, or run:

```sh
sh /usr/share/swoopdl/extension/install-local.sh
```

For the extracted tar.gz package, run `sh extension/install-local.sh` from its folder. The helper checks the package layout and common Linux binary directories, then registers the host and opens the browser setup page. Use `--app-dir /path/to/bin` for a custom directory, or `--browser chromium` or `--browser firefox` to select a family.

An AppImage mount is temporary. Extract the AppImage into a permanent folder before using local browser setup:

```sh
./Swoopdl-<version>-linux-x86_64.AppImage --appimage-extract
sh squashfs-root/usr/share/swoopdl/extension/install-local.sh
```

Replace `<version>` with your package version. Keep the extracted folder in place. Install a .deb or .rpm instead if you prefer a fixed system location. Do not run the user setup helper with `sudo`.

### macOS

1. Open the disk image and copy **Swoopdl.app** to Applications.
2. Double-click **Set up browser extension.command** in the disk image. It uses the installed app, rather than the temporary disk image path.
3. Approve the local extension in your browser as described below.

The files are inside `Swoopdl.app/Contents/Resources/extension`. The same setup launcher is bundled there. Keep the app in Applications after registering its native messaging host.

### Firefox

For a permanent install, open `about:addons`, choose **Install Add-on From File** from the gear menu, and select the Mozilla-signed `sdl-firefox.xpi` from your package or a signed XPI supplied with the release. Approve the prompt, restart Firefox, then reopen the Swoopdl toolbar popup to confirm it still connects.

If you have the unsigned development bundle:

1. Open `about:debugging#/runtime/this-firefox` in Firefox.
2. Choose **Load Temporary Add-on** and select the bundled `sdl-firefox.xpi`.
3. Check the extension is enabled, then try a download.

Firefox removes temporary add-ons when it closes. To switch to a signed copy, restart Firefox first to clear the temporary one. For upgrades, install the newer signed XPI from the same menu.

### Chrome, Edge, Brave, Opera and Vivaldi

1. Open your browser's extensions page, such as `chrome://extensions`, `edge://extensions`, or `brave://extensions`.
2. Enable **Developer mode**.
3. Select **Load unpacked** and choose the bundled `chromium` folder, not a ZIP file.
4. Keep **Swoopdl** enabled. Pin its toolbar button if you want quick access to connection status.

The setup helper prints the correct local folder. On Windows, it is the `extension\chromium` folder inside your installation. On Linux or macOS, use the `chromium` folder next to the setup helper. Organization policies may prevent developer extensions; ask your administrator rather than changing browser policies.

### Firefox signing for maintainers

1. Build the unsigned submission file with `pwsh -File tools/extension/pack.ps1`. Use `target/extension/sdl-firefox.xpi`.
2. Sign in to Mozilla Add-ons, upload the XPI for self-distribution (**On your own**), and download the signed XPI after Mozilla processes the submission. Submit later versions under the same add-on. Keep Gecko ID `integration@swoopdl.example` to preserve native messaging and installed upgrades. [Mozilla signing guide](https://extensionworkshop.com/documentation/publish/signing-and-distribution-overview/)
3. Keep the downloaded file outside `target/extension`. To embed it, set `SDL_FIREFOX_SIGNED_XPI` to its absolute path before running the platform package builder. For a standalone offline bundle, pass `-FirefoxSignedXpi <path>` to `tools/extension/pack.ps1`. The packer checks the version, add-on ID, native messaging permission, and presence of signature files. It copies the returned XPI byte for byte into the bundle. Firefox verifies the signature during installation.
4. Test the signed build in standard Firefox with a fresh profile. Register the bundled native host, install and restart Firefox, and check for a connection in the toolbar popup. Then install a newer signed XPI with the same ID over the previous one, restart, and check that the version changed and the connection still works.

Chrome Web Store publication is deferred while its developer registration fee is outside the publishing budget. [Chrome Web Store registration](https://developer.chrome.com/docs/webstore/register)

### Safari (macOS)

Open the installed `Swoopdl.app`, then enable Swoopdl in **Safari → Settings → Extensions**. The macOS build embeds `Swoopdl.appex` inside the app. The Safari ZIP is for the macOS build or testing the web assets. Without Apple distribution signing, the embedded extension is a development build and Safari requires its developer testing setting to load it.

### From the plain zip

The Windows plain and portable ZIP packages include an `extension` folder. Run its `install-local.ps1` helper to register the adjacent native host and load the extension locally. Registration is explicit and writes native messaging entries for your Windows account, even for a portable copy.

To unregister the helper, run `swoopdl-nmhost.exe --unregister` from the same application folder. If you want a registry-free portable copy, skip browser setup and use **Add URL**, the clipboard, or the drop target.

The application's integration diagnostic still flags portable mode. Manual host registration is not proof that the portable copy has the same support status as an installed copy; use the installed package for the normal browser integration path.

### Updating the extension

Install the matching Swoopdl package and use its bundled extension files. Reload the unpacked Chromium extension from the browser's extensions page after updating. For an unsigned Firefox package, load the matching XPI again after restarting Firefox. Bundled extensions do not receive automatic browser-store updates.

## What it takes

When you click a download, the extension checks SDL's Options:

- **Options → General → Use advanced browser integration** turns on automatic download capture. Manual actions, including the video button, can still send a download you choose.
- **Options → General → Capture downloads from the following browsers** must have your browser ticked.
- **Options → File types → Automatically start downloading the following file types** must list the file's type. The list starts with the usual ones: ZIP, RAR, 7Z, EXE, MSI, ISO, DMG, DEB, RPM, APPIMAGE, MP3, MP4, MKV, WEBM, PDF, AI models such as GGUF and SAFETENSORS, 3D files such as GLB and STL, and many more. Anything else can be added to the list.
- **Options → File types → Don't start downloading automatically from the following sites** must not list the site. Names are separated by spaces, and `*` matches any part, as in `*.update.microsoft.com`. **Edit list ...** below it lists whole addresses to leave alone, one per line (`https://example.com/private/*`).
- **Options → File types → Don't take files smaller than** leaves small files (a receipt, an icon) to the browser. 0 takes any size.
- The extension must be allowed to read the site. When you limit it to some sites (or **On click**), it can't pass your sign-in on, so it leaves those sites' downloads to the browser.

![Options, General: Use advanced browser integration and the list of browsers SDL takes downloads from](images/help/options-integration.webp)
*1 must be on, and 2 your browser ticked.*

When the browser keeps a download, the extension's button says which of these left it there, with the file's name, and SDL's log has a line for each one (`logs\sdl.log` in [SDL's data folder](crash-reports.md#where-reports-are-kept)).

Both the address you clicked and the one its redirects led to are checked, so a site you excluded stays excluded even when it sends you to another server. Everything else stays with the browser. Changes in Options reach the browser within a minute; you don't need to restart it.

When SDL takes a download, it gets the browser's file name, size and type with it, so **Download File Info** shows them at once without asking the server again. A download from a form (a button that posts and gets a file back) is posted again by SDL with the form's data; a form that sends a file stays with the browser.

When SDL takes a download, the browser's own copy is cancelled and removed from the browser's download list. In Firefox and the browsers built on it (Waterfox, Zen, LibreWolf), SDL takes it as soon as the server answers, before the browser asks *What should … do with this file?*: for a file SDL takes, that question never shows (Waterfox asks it for every new type of file). Files SDL doesn't take get the question as before. **Download File Info** opens in SDL (unless you turned it off in **Options → Downloads**). Cancelling there doesn't hand the download back to the browser.

<!-- steps -->

1. ![Download File Info in SDL for a file clicked in the browser](images/help/catch-file-info.webp)
   *Click a download link in the browser: Download File Info opens in SDL.*
2. ![The progress window of a download coming in over several connections](images/help/catch-progress.webp)
   *Start Download: the progress window shows it coming in.*
3. ![Download complete, with Open, Open with..., Open folder and Close](images/help/catch-complete.webp)
   *Download complete: Open the file, or Open folder.*

Downloads from a private window use that window's cookies, never the normal ones, and aren't kept in SDL's list after it closes.

Files SDL downloads from the browser are marked as coming from the internet, as the browser marks its own: Windows checks a program with SmartScreen before it runs and Office opens a document in Protected View.

## Files the browser would open

A PDF, a song or a video that the browser would show or play itself goes to SDL too, when its type is in **Options → File types** (not on the excluded sites). To turn this off, untick **Also take files the browser would open** in **Options → General → Keys...**. This needs a Chromium browser (Chrome, Edge, Brave, Opera, Vivaldi) version 128 or later, or Firefox.

## The toolbar button

The extension's button shows whether the browser reaches SDL. A red **!** means it doesn't; click the button to see why, and **How to fix it** opens the matching section of [The browser and SDL aren't connected](browser-help.md). The button also:

- **Take downloads from this browser**: untick it to pause, and every download stays with the browser until you tick it again.
- **Never take downloads from** the current site: adds it to SDL's excluded sites.
- **Open Swoopdl** and **Options...**.
- **Media on this page**: what the page has loaded that SDL can download (see below).

## A VPN or proxy extension

A VPN or proxy extension is a proxy for the browser only. Switch on **Send downloads through this
browser's proxy or VPN extension** in the extension's toolbar popup (it's off as installed), and
SDL downloads what it takes from the browser through the same proxy (with **Options → Proxy /
Socks → Use proxy/socks from a browser's request**, on by default; see
[Options](options.md#proxy--socks)). Switched off, the extension reads nothing of the browser's
proxy.

- **Firefox** asks you once, at the switch, to allow the extension to read the browser's proxy;
  switching it off takes that permission back. SDL gets the proxy the browser's own request for
  the file took, including the ones a VPN extension picks for each request.
- **Chrome, Edge, Brave, Opera and Vivaldi** can't ask for that permission at the switch, so the
  extension has it from the install (Chrome counts it under the access to every site the extension
  already asks for, so it adds no line to the install prompt and the update asks for nothing new).
  The switch asks nothing. SDL gets the browser's effective proxy, whoever set it (a VPN or proxy
  extension, a policy, the command line): a fixed server for the download's scheme (`http`,
  `https`, `socks4`, `socks5`), unless the address is on its bypass list, or its proxy auto-config
  script (by its address or inline). With no proxy, or the system's, nothing is sent and SDL goes
  by its own Options. A QUIC proxy can't be shared.

In both, the proxy's login is never read: a proxy that asks for the VPN extension's own login
can't be shared, and the download says so rather than going without it.

## Media on this page

Some pages play a video without a link to it, and some players hide it from the download button
too. The toolbar button lists what the page has loaded, so you can still save it:

- **Streams**: HLS (`.m3u8`) and DASH (`.mpd`), the way most sites play long videos. Each stream
  is listed once, however many qualities its player switched between, with its qualities (`1080p ·
  720p`) and its length when the extension can read them. A stream whose address doesn't end in
  `.m3u8` or `.mpd`, served as plain text, is found too: when you open the list (or press the
  download button over its player) and the player plays a stream, the extension reads the first
  few kilobytes of what that player fetched to recognise it. Nothing is read until you ask.
- **Video and sound files** the page played (MP4, WebM, MP3 and the like), with their size and,
  for a video, its picture size.

Start the video first: the list fills as the page loads things, and it's emptied when the tab goes
to another page. With **Prefix media file names with the page title** on, a file from the list is
named after the page, then its own name (`The page - clip.mp4`). Click **Download** beside one: a stream opens SDL's **Download video from a page**
window, which reads its qualities (yt-dlp does the work); a file goes to SDL's list like any other
download. Your cookies for its server, the page as the referrer and your browser's User-Agent go
with it, as they do for a link you click.

Pieces of a stream (its segments) are never listed. A copy-protected stream (DRM: Widevine,
PlayReady, FairPlay, as most paid streaming services use) is listed as **Protected**, with no
**Download** button: no tool may break that protection, and SDL doesn't try.

This needs nothing more from you: the extension already sees what the browser downloads in order
to hand downloads over. What it notes stays in the browser's memory and is forgotten when the
browser closes.

## Right-click: Download with Swoopdl

Right-click a link, a video, a sound or a picture and choose **Download with Swoopdl**. SDL downloads it whatever its type: you asked for it, so the file types list and the excluded sites don't apply here (they only decide which downloads SDL takes over by itself). A video that plays as a stream goes to the **Download video** window with the stream its player loaded (HLS or DASH), as the [button over videos](#the-download-button-over-videos) sends it, with your cookies for the stream's server and the page as the referrer.

Select part of a page and right-click it for **Download selected links with Swoopdl**, or right-click the page for **Download all links with Swoopdl**: the links open in **[Link grabber](link-grabber.md)**, sorted into packages, where you tick the ones you want.

If SDL can't be reached when you choose one of these, the help page opens at the section that explains why.

## The download button over videos


Hover a video or focus its player with the keyboard to show **Download with Swoopdl** near the top-right edge. Click it to open SDL's **Download video from a page** window, which looks up available qualities. It uses the video you picked, the stream its player loaded (HLS or DASH), or the page address. If it cannot identify the video, check [Media on this page](#media-on-this-page) in the toolbar popup. Embedded players and visible audio controls can also show the button.

The button and its menu follow the site's light or dark mode and update when the page switches themes. If an embedded player exposes no theme, SDL uses its parent page's theme when both pages share an origin. The browser's color preference supplies the fallback.

The button fades when the pointer leaves or rests, during playback and while paused. It stays visible while you use its controls or focus the player with the keyboard. It skips tiny players and small short muted loops such as animated backgrounds. In fullscreen it follows the video when the player allows it. On copy-protected video (DRM), it reports that the video cannot be saved.

- **Move it**: drag it anywhere along the video's edge; it snaps to the nearest edge and stays there on that site.
- **Its menu** (the arrow next to it): see media detected in the player's frame, with format, resolution, and size where available. Select a file to send it to SDL or a stream to open its desktop quality picker. Protected items are marked and cannot be selected. The menu also includes **Hide on this video**, **Never on** the site, and **Button settings...**.
- **Turn it off, or see the sites it stays off**: **Options → General → Customize SDL Download panels in browsers → Edit...**.

![The Download panels settings: the button on or off, and the sites it never shows on](images/help/download-panels.webp)
*Options → General → Edit...: turn the button off, or list sites it never shows on.*

The video button uses the **Download panels** settings independently of automatic capture. The browser must be enabled and have permission to read the site. You can turn the button off globally or hide it for a site.

## Keys to force or prevent capture

Hold **Alt** while clicking a link to let the browser download it instead of SDL. In Firefox, Alt+click saves a link only when its `browser.altClickSave` setting is on (in `about:config`); otherwise right-click the link and choose **Save Link As...**, which the browser keeps. **Options → General → Keys...** says so, and holds **Also take files the browser would open**.

To keep a site's downloads in the browser for good, use the toolbar button's **Never take downloads from**, or add the site to **Don't start downloading automatically from the following sites**. To keep a file type in the browser, take it off the file types list.

## When SDL isn't running

You don't need to start SDL first. When the browser hands over a download and SDL isn't running, the helper starts it and passes the download on.

If SDL can't be reached at all (it was uninstalled, or the helper isn't registered), the download stays with the browser, so nothing is lost, and the toolbar button shows a red **!**. See [The browser and SDL aren't connected](browser-help.md), or run **Options → General → Test browser integration...**.

![Options, General with Test browser integration...](images/help/test-integration.webp)
*Test browser integration... says whether the browser reaches SDL.*

## Next steps

- [Tutorial: catch downloads from your browser →](guide-catch-browser-downloads.md)
- [Change which file types SDL takes →](options.md)
- [If the browser doesn't hand downloads over →](troubleshooting.md)
