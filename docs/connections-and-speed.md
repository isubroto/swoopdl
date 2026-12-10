# Connections and speed

[← Back to docs index](README.md)

## The progress window

Each running download has its own progress window. It opens when the download starts; to open it again, double-click the download in the list.

![The progress window](images/progress.webp)

In Fluent, Win, and Mac, the progress window opens in compact view with the speed, time left, progress, and download controls. Select **Full view** for connection details, the last 60 seconds of speed readings, the speed limiter, and completion options. A custom theme can choose the panel and the initial view.

The **Download status** tab shows:

- **Status** — **Connecting...**, **Receiving data...**, **Paused**, **Complete** or the error.
- **File size**, **Downloaded** and **Transfer rate**.
- **Time left**.
- **Resume capability** — **Yes** if the server lets SDL continue the download later, **No** if it doesn't.
- **Server** — where the server is, and how near. See [Where the server is](#where-the-server-is).

**Show details >>** (open by default) adds the connection view:

- A bar of the whole file, showing where each connection started and how far it has got (**Start positions and download progress by connections**).
- A table with one row per connection: its number, how much it has downloaded, and what it is doing right now.

The buttons:

- **Pause** stops the download and keeps what it has; **Resume** continues it.
- **Cancel** stops the download and closes the window. The download stays in the list and can be resumed.
- Closing the window with its close box keeps the download running.
- **Hide to the notification area** (a short dash with an arrow down to the corner; on Windows in
  the title bar, left of Minimize) puts the window in the notification area; **Downloads in
  progress** in the tray icon's menu brings it back. See [The tray icon](getting-started.md#the-tray-icon).

## Where the server is

**Download File Info**, the progress window and **Properties** show where a download's server is: its country's flag and name, then the time a round trip to it takes, such as **about 24 ms (near)**.

- **Near** (green): under 60 ms, usually the same country or the next one.
- **Medium** (amber): 60 to 150 ms, usually the same continent.
- **Far** (red): over 150 ms, usually another continent. A far server is often slower, and more connections help it most.

Hover over the line for the server's address and how the time was measured.

How SDL knows:

- **The country** comes from a table of address ranges that comes with SDL ([IP to Country Lite by DB-IP](https://db-ip.com), CC BY 4.0), looked up on your computer. SDL never sends the address anywhere to ask where it is. The table is updated with each release; an address that has moved since may show its old country.
- **The time** is measured from the download's own connections, as each one opens: SDL sends nothing extra to the server. It is an estimate (the time to open a connection, divided by its round trips: one for http, two for https), so it says **about**. The quickest connection counts.
- **A server on your computer or your local network** shows as such, with no flag.
- **Through a proxy**, SDL only sees the proxy, so it says **through a proxy** (with the proxy's country when it knows it) instead of guessing the server's. A VPN that works at the system level can't be seen: the country is then the server's, but the time includes the VPN's detour.
- **A content delivery network** (Cloudflare, Amazon CloudFront, Fastly, Akamai and others) serves a file from a server near you, not from the site owner's. The tooltip says so: the place is the network's server, not where the site is.
- Torrents, videos and galleries have no single server of SDL's own (peers, or yt-dlp's and gallery-dl's), so their windows don't show one.

**Properties** keeps what the last run saw, so a finished download still shows where it came from.

Two more tabs:

- **Speed Limiter** — a limit for this download only. See below.
- **Options on completion** — shows where the file will be saved. Untick **Show download complete dialog** to skip the **Download complete** box for this file only.

**Hide tab** takes a tab off this download's window and goes back to **Download status**. To bring the tabs back, right-click the tab row and choose **Show hidden tabs**; closing the window and opening it again brings them back too.

## When a download finishes

**Download complete** shows the file's size, its address and where it was saved. Choose **Open**, **Open with...**, **Open folder** or **Close**. On Windows you can also drag the small box at the bottom right into Explorer, an email or a chat to drop the file there. The window shows above your other programs until you click it, without taking the keyboard from the one you're typing in.

Tick **Don't show this dialog again** to stop seeing it. It can be turned back on in **Options → Downloads → Show download complete dialog**.

## How SDL uses connections

SDL splits a file into parts and downloads them over several connections at once:

- It uses **8 connections** by default. You can set 1 to 32 in **Options → Connection → Default max. conn. number**, or up to 128 after ticking **Allow more than 32 connections** there. More connections help only when the server sends each one at a limited speed and allows that many from one address; most servers allow far fewer.
- When a connection finishes its part, it takes over half of the largest part still left, so no connection sits idle while another one is still working.
- A connection that is far slower than the others is dropped and opened again.
- Some servers allow only a few connections. SDL notices this and stops asking that server for more. What it has learned shows in **Options → Connection** under **Exceptions**, marked **(auto)**.
- You can set a number for a server yourself: **Options → Connection → New**, then type the server's name and the number of connections.

Each connection writes straight into the file's place on disk, in a part file named `<name>.sdl.part` next to the final file. When every part is done, SDL checks the size and renames it. There is no temporary folder and no joining step at the end.

## Resuming

A download resumes where it stopped: after you stop it, after the connection drops, or after Windows or SDL crashes. SDL saves how far each part has got as it goes.

- A connection that fails is retried on its own. The progress window's table shows **Retrying** and the reason.
- To continue a stopped download, select it and click **Resume** on the toolbar (or **File → Download Now**).
- Before continuing, SDL checks that the file on the server is still the same. If it changed, the download stops with **the file changed on the server**. Use **Redownload** to start again from the beginning.
- If **Resume capability** is **No**, the server can't send a file in parts. SDL then downloads it over one connection, and a download that stops has to start over.

[Resume a broken download](guide-resume-broken-download.md) covers expired links too.

## HTTP mirror failover

For a queued or paused HTTP(S) file download, open **Verify checksum** and enter a trusted SHA-256 or SHA-512 hash. Then open **File Properties** and enter alternate URLs for the same file, one per line in fallback order. Use HTTPS mirrors for an HTTPS primary URL. Mirror requests use their own session and receive no headers from the primary request.

Swoopdl tries the primary first. If that source fails, each mirror starts a fresh copy. Swoopdl saves the first copy that matches the checksum. If failover is stopped or all mirrors fail, the primary's resumable data stays available. Expect a mirror to use additional disk space while that data is retained.

### GitHub asset mirrors

Set `SWOOPDL_GITHUB_MIRRORS` in the environment before starting Swoopdl or `swoopdl-cli`. Supply a whitespace-separated list of HTTPS proxy bases you trust. Each proxy must accept the full GitHub URL appended after a slash, as in `https://proxy.example/https://github.com/owner/repo/releases/download/v1/file.zip`.

Swoopdl recognizes public GitHub release downloads, raw files, and source archives. Set a trusted SHA-256 or SHA-512 under **Verify checksum** in the app, or use `--checksum` with `swoopdl-cli get` or `resume`. Swoopdl skips automatic mirrors for URLs with credentials, queries, or fragments and for requests with cookies or authorization headers.

For a new download, Swoopdl probes up to four configured GitHub mirrors at a time. It reuses the first response ready to download and publishes the file only after the checksum matches. If no mirror is ready within three seconds, or the selected mirror fails, Swoopdl tries GitHub. If GitHub fails, it tries mirrors from **File Properties** and then the remaining configured GitHub mirrors in order.

Resumed downloads start from their saved source. A mirror transfer uses a separate temporary file and starts over if you pause it.

## Through your VPN only: the network adapter and its kill switch

**Options → Proxy / Socks → Network adapter** holds every connection SDL opens to one network
adapter, usually your VPN's: downloads, FTP, torrents, video pages and galleries, SDL's own
downloads and the update check. It works as a kill switch: when the adapter disconnects, or the
VPN is switched off, nothing goes out through your normal connection. Running downloads stop with
**… is not connected**, and start again by themselves when the adapter is back. The line under
the list shows the adapter's address, or that it isn't connected. Details in
[Options → Proxy / Socks](options.md#proxy--socks) and, for torrents, in
[Torrents and your security](torrent-security.md).

## The DNS

**Options → Connection → DNS** chooses who turns the servers' names into addresses: the system's
DNS (the default), or an encrypted one (DNS over HTTPS or TLS) such as Cloudflare, Google, Quad9,
AdGuard, NextDNS or your own. With a network adapter chosen, SDL asks it through the adapter, so
the names stay inside your VPN too. See [Options → Connection](options.md#connection).

## Per-host download profiles

Open **Options → Connection → Per-host download profiles** to add or edit a profile.
Use `files.example.com` for one host or `*.example.com` for the domain and its subdomains.
The app uses the exact match first, then the most specific wildcard.

- **Download folder** overrides the category folder. Relative paths start in Downloads.
- **Queue** sets the default for **Download Later**. You can choose another queue when prompted.
- **Speed limit**, **Max. connections**, and **Retry count** set the file transfer defaults. A retry count of 0 disables automatic connection retries.
- **Proxy** applies to HTTP and HTTPS transfers. Choose the app's proxy settings, a direct connection, the system proxy, or a manual HTTP or SOCKS5 URL. A proxy supplied by the browser takes priority when browser proxy use is enabled.

Blank fields inherit the usual defaults. Save the profile editor, then save Options.

## Speed Limiter

The Speed Limiter keeps SDL from using all of your connection.

### For every download

1. Choose **Downloads → Speed Limiter → Settings...**.
2. Set **Maximum download speed for one file** in KBytes/sec. It starts at 10, so set it before you turn the limiter on.
3. Click **OK**.
4. Choose **Downloads → Speed Limiter → Turn on**. **Turn off** gives full speed again.

**Always turn on Speed Limiter on Swoopdl startup** turns it on each time SDL starts.

A torrent counts as one file here: each torrent gets the limit of its own. A download with a limit of its own (see [For one download](#for-one-download)) keeps that one.

### For all downloads together

In the same window, tick **Limit all downloads together to** and set the speed. This caps SDL as a whole, however many files are downloading, torrents included. When torrents and other downloads run at the same time, each side gets at least half of the speed, and more when the other side needs less: a torrent going slowly leaves the rest to the other downloads, and the other way round. It applies whenever it is ticked, whether the per-file limiter is on or off.

Tick **Only while I'm using the computer** to apply it only while you use the mouse or keyboard. After a minute without input, SDL goes back to full speed.

![Speed Limiter settings](images/speed-limiter.webp)

### Download priority and the 85% target

Measure your internet connection while it is idle. Enter **Measured download Mbps** in
**Downloads → Speed Limiter → Settings**. SDL shows its combined transfer rate beside a target
of 85% of that reference. Use the measured speed of the internet connection in Mbps. Enter
`0` to disable the target.

New HTTP(S) downloads can open additional connections when SDL's aggregate rate stays below the
target and the server supports byte ranges. With the factory connection setting, priority starts at
eight connections and can grow to sixteen. Explicit site connection limits, other configured
connection ceilings, and the server's learned limit still apply. Transfers with an active
speed cap do not open priority connections. SDL can use capacity above the target.

Enter **Measured upload Mbps** to leave upstream headroom for acknowledgements while a download
is active. SDL limits its combined torrent uploads to 85% of that upstream reference during this
time and also honors a lower upload limit you set. Normal upload settings resume after
downloads stop.

A fast connection can still be bottlenecked by a server, torrent peers, Wi-Fi, a VPN, disk speed,
or other traffic. The target drives SDL's transfer decisions and provides a reference for the
measured rate. Link capacity and system resources remain shared with other applications.

### For one download

In the download's progress window, open the **Speed Limiter** tab:

1. Tick **Use Speed Limiter**.
2. Set **Maximum download speed** in KBytes/sec. The new limit applies at once.
3. Tick **Remember Speed Limiter settings for this file on download stop/resume** to keep this limit for the file: it applies again when you resume it later, even after restarting SDL.

For a torrent, the limit is that torrent's alone; the others keep theirs. A torrent can't be held under 16 KBytes/sec: a lower limit gives it 16.

> Some servers drop the connection when the speed is very low. Avoid a tight limit for servers that can't resume (**Resume capability: No**).

## Next steps

- [Keep some speed for everything else →](guide-keep-speed-for-everything-else.md)
- [Resume a broken download →](guide-resume-broken-download.md)
- [Connection settings in Options →](options.md)
