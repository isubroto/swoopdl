# Adding downloads

[← Back to docs index](README.md)

There are several ways to give SDL something to download. Most of them end in the same window, **Download File Info**, where you choose where the file goes.

## Add URL

1. Copy the file's address (in a browser: right-click the link → **Copy link**).
2. Click **Add URL** on the toolbar, choose **Tasks → Add new download**, or press **Ctrl+N**.
3. **Enter new address to download** opens. If the clipboard holds a web address, it is already filled in. The arrow at the end of **Address** lists the last 20 addresses you entered; pick one to use it again. Right-click the box for **Cut**, **Copy**, **Paste**, **Delete** and **Select all**.
4. If the server needs a user name and password, tick **Use authorization** and type them.
5. Click **Download**.

SDL takes `http://`, `https://`, `ftp://`, `ftps://`, `ftpes://`, `ed2k://` and `magnet:` addresses. Anything else gets **Invalid address**.

You can also paste `thunder://`, `flashget://`, and `qqdl://` links. Swoopdl decodes the link and handles the enclosed address as if you had pasted it directly.

![Enter new address to download, with the Address box, Use authorization and Download](images/help/add-url.webp)
*The numbers are the steps above: 3 the address, 4 a login if the server needs one, 5 Download.*

If the address is a video's page (YouTube, Vimeo, TikTok and others), the video window opens instead. See [Video downloads](video.md). A magnet link opens **Add torrent**; see [Torrents](torrents.md).

## FTP and FTPS

FTP downloads work like web downloads: several connections at once, pause and resume, and the
same progress window.

- `ftp://` — plain FTP.
- `ftpes://` — FTP secured with TLS from the start of the session (explicit FTPS, `AUTH TLS`, usually port 21). Use it when the server says it supports TLS.
- `ftps://` — implicit FTPS, port 990 unless the address gives another.

The server's certificate is checked against Windows' (or the system's) trusted certificates, as
for `https://`. A Linux system without them (a minimal install without the `ca-certificates`
package) still downloads over plain HTTP and FTP; each secure download then fails at once, saying
to install that package.

**Logging in.** Write the login in the address (`ftp://user:password@server/folder/file.iso`),
tick **Use authorization**, or save it in **Options → Sites Logins**. Without one, SDL logs in as
`anonymous`. The path is relative to the folder the login starts in; to start from the server's
root, write `%2F` after the server (`ftp://server/%2Fpub/file.iso`).

**Resuming.** SDL keeps the file's size and modification time. If either has changed when you
resume, it says the file changed on the server instead of mixing two versions
(**Options → Downloads → Ignore file modification time changes** skips the time check). The
password is not written to the resume file next to the download: SDL gives it again when it
resumes.

**Connections.** Passive mode is used by default. **Options → Proxy / Socks → Use FTP in PASV
mode** switches it off for servers that only take active connections. FTP connects to the
server directly, not through the HTTP proxy.

Browsers no longer download `ftp://` links themselves. Right-click one and choose **Download with
Swoopdl**, or copy it and use **Add URL**.

## eD2k file links

1. Open **Options → Connection → eD2k settings** and choose **Install Kelpie**. Swoopdl verifies the Kelpie v0.2.0 binary against a pinned SHA-256 digest. Use **Browse** if you already have a Kelpie protocol 1 executable.
2. Choose **Refresh server list** to fetch `server.met`, or enable **Kad** and choose **Refresh Kad list** to fetch `nodes.dat`. You can also browse to local lists. A file link with a direct peer address can run without either list.
3. Confirm both dialogs and paste the `ed2k://` file link into **Add URL**.

Enable **Refresh stale lists on startup** to refresh managed lists older than one day. Local list selections take precedence over managed lists.

Desktop eD2k downloads and seeds share one Kelpie session and one TCP and UDP listen port. Set **Listen port** to **0** to let Kelpie pick the port. **Map ports on the router** requests automatic forwarding on direct connections. Network settings that differ from the current session take effect when it has no active transfers. The session closes after one idle minute.

Transfers use system DNS with an unbound network adapter. Configure an explicit SOCKS5 proxy or choose **No proxy / socks** and clear **Use proxy/socks from browser's request**. Kelpie still listens for inbound TCP when using SOCKS5. The eD2k settings dialog shows the server connection and ID, Kad node count and firewall status, and any detected SOCKS5 or carrier-grade NAT issues.

**Upload limit** caps combined eD2k uploads in KiB/s. The lowest active per-file download limit caps combined eD2k downloads. Shared queue and global download speed limits must be off.

Kelpie checks the file's eD2k hash and can upload verified parts during the download. To keep sharing after completion, enable **Seed after download** and set an optional time or ratio limit. Right-click a completed download and choose **Seed eD2k file** to seed until you choose **Stop Download**.

To resume a paused download, keep the `.sdl.part` and `.sdl.json` files, the `.sdl.ed2k` directory beside the destination, and the `ed2k/state.json` file in Swoopdl’s data folder. Keep the original download path. Standalone and older transfers with their own state inside `.sdl.ed2k` still resume with a separate Kelpie process. [CLI setup and resume](command-line.md#ed2k)

## Google Drive links

Paste a Google Drive link as it is, the one **Share → Copy link** gives:

- `https://drive.google.com/file/d/…/view?usp=sharing`, with or without `/view`;
- `https://drive.google.com/uc?id=…&export=download` and `https://drive.google.com/open?id=…`;
- `https://docs.google.com/document/d/…/edit` (and Sheets, Slides, Drawings).

SDL downloads the file itself, as it was uploaded (a video comes in its own format, not the
player's copy), with its real name and size, over several connections, and it can resume. For a
large file, Drive shows a page that says it **can't scan this file for viruses**; SDL goes past
it as **Download anyway** does.

**Google Docs, Sheets and Slides** come as Word (`.docx`), Excel (`.xlsx`) and PowerPoint
(`.pptx`) files, and Drawings as `.png`. These files are made when they are asked for, so their
size is unknown until they arrive and they can't be resumed: a cut-off download starts again.

**Files that aren't shared with everyone.** Right-click the link in the browser and choose
**Download with Swoopdl**, or use Drive's own **Download** button: the extension
passes your browser's Google sign-in with the download. SDL never asks for or keeps your
password. Without a sign-in, SDL says the file **needs you to sign in**.

**When Drive won't give a file.** Drive limits how often a file can be downloaded: after many
downloads in a day it answers "too many users have viewed or downloaded this file recently".
SDL shows Drive's own words and writes nothing. Try again later (it can take up to a day), or
sign in to Google in your browser and download from there, which often gets past the limit. SDL
doesn't try to get around it. A file whose owner turned off downloading, or that your account
can't open, gets **no access**.

**The video button over a Drive video** downloads the original file, not one of the player's
smaller copies.

**Folders** aren't downloaded yet: a folder's link gets **this is a Google Drive folder, not a
file**. Open the folder in the browser and download its files from there.

## Download File Info

SDL asks the server for the file's name and size, and shows them in **Download File Info**:

- **URL** — the address.
- **Category** — chosen from the file's type (Compressed, Documents, Music, Programs, Video or General). Each category has its own folder. **+** beside it makes a new category.
- **Save As** — the folder and file name. You can type another, pick one of the last 20 folders you saved to from the arrow at its end, or choose a folder with **...**.
- **Remember this path for "…" category** — tick it to make the folder you typed the category's folder from now on.
- **Description** — a note of your own. It shows in the list's **Description** column and Find can search it.
- **Server** — where the server is: its country's flag and name, and how long a round trip to it takes. See [Where the server is](connections-and-speed.md#where-the-server-is). It stays blank when the browser handed the download over with its name and size, since SDL didn't need to ask the server.

![Download File Info for a ZIP file: its address, the Compressed category, the folder it goes to, its size, and the Download Later, Start Download and Cancel buttons](images/help/download-file-info.webp)
*1 the category, 2 where the file goes, 3 start now, 4 or put it in a queue.*

Then choose:

- **Start Download** (or **Enter**) — download now. The progress window opens.
- **Download Later** — add it to a queue without starting. See below.
- **Cancel** (or **Esc**) — add nothing.

By default SDL starts downloading while this window is open, so no time is lost while you decide. **Cancel** drops what it fetched. You can turn this off in **Options → Downloads → Start downloading immediately while displaying "Download File Info" dialog**.

If the folder doesn't exist yet, SDL asks **Do you want to create it?** before it starts.

## Download Later

**Download Later** puts the download in a queue instead of starting it. By default SDL asks which one: pick the queue under **Add to queue**, and tick **Start the queue now** if you want it to run straight away. **Cancel** leaves the download in the list, in no queue.

To skip that question and always use the **Main download queue**, turn off **Options → Downloads → Show queue selection panel on pressing "Download Later" button**.

More about queues in [Queues and the Scheduler](queues-and-scheduler.md).

## From the clipboard

With **Options → General → Offer to download links copied to the clipboard** ticked (it is, unless you turned it off), when you copy a link to a file type in **Options → File types** (ZIP, EXE, MP4, PDF and many more), **Download File Info** opens with it filled in, ready for **Start Download**. Links to other pages are left alone. With **Options → Downloads → Show start download dialog** off, the download starts at once instead. Only links copied while SDL runs are taken, never one that was already there.

## Drag and drop

1. Choose **Tasks → Show drop target**. A small box with the SDL icon appears and stays on top of other windows.
2. Drag a link from your browser onto it. SDL adds it as if you had used **Add URL**.

You can also drop magnet links and `.torrent` files on it. Drag the box to move it, and double-click it to bring the main window back. Right-click it for **Show Swoopdl**, **Add new download** and **Hide drop target**.

## Batch download: many numbered files

For files whose names differ only by a number or a letter, such as `photo001.jpg` to `photo150.jpg`:

1. Choose **Tasks → Add batch download**. (**Tasks → Add batch download from clipboard** fills in a copied address.)
2. In **Address**, write the address with one asterisk where the number or letter changes: `https://example.com/photo*.jpg`.
3. Under **Replace asterisk to**, choose **Numbers** or **Letters**, then **From** and **To**.
4. For numbers, set **Wildcard size** to the number of digits. With 3, the files are `photo001.jpg`, `photo002.jpg` and so on.
5. If the server needs a login, tick **Use authorization**.
6. Check **First file**, **Second file** and **Last file**, then click **OK**.

The downloads go to a queue. As with Download Later, SDL asks which queue unless you turn off **Options → Downloads → Show queue selection panel on closing batch download dialogs**.

![Batch download: an address with an asterisk, what replaces it, and the first, second and last file](images/help/batch.webp)
*One asterisk in the address, then numbers or letters from–to.*

## A list of links

To add every link in a text file:

1. Choose **Tasks → Import → From text file**.
2. Pick the file. **Link grabber** lists every web address SDL found in it, in packages.
3. Untick the addresses you don't want (**Check all** and **Uncheck all** help), then click **Add to queue**.

![Link grabber listing the links of a page in packages, with their names, sizes and whether they are online](images/help/link-grabber.webp)
*Link grabber: untick what you don't want, then Add to queue.*

The downloads join the **Main download queue**, ready to start (**Start** starts it too). **Tasks → Import → From IDM export file** reads an `.ef2` file, with each download's referrer and cookies.

### Import Metalink files

Choose **Tasks → Import → From Metalink file** or drop a `.meta4` or `.metalink` file onto the download list. Review the files in Link Grabber, then choose **Add to queue** or **Start**. The importer uses HTTP(S) sources and preserves each file's name, declared size, strongest supported whole-file checksum, and mirror order. Automatic mirror failover requires a SHA-256 or SHA-512 checksum from a trusted manifest. [HTTP mirror failover](connections-and-speed.md#http-mirror-failover)

**Tasks → Link grabber...** opens the same window empty: paste text with links in it (**Ctrl+V**). See [Link grabber and archives](link-grabber.md) for the packages, the archive password and extracting archives when they are downloaded.

To save your own list, use **Tasks → Export → To text file** (one address per line) or **To IDM export file**.

## When the address is already in the list

By default SDL asks what to do when you add an address it already has. You can choose a fixed answer in **Options → Downloads → If a duplicate download link is added**:

- **Show a dialog and ask what to do.**
- **Add the duplicate with a numbered file name**
- **Add the duplicate and overwrite the existing file**
- **If existing file is complete, show download complete dialog; otherwise resume it.**

## Next steps

- [Send browser downloads to SDL →](browser-integration.md)
- [Watch a download in the progress window →](connections-and-speed.md)
- [Queue downloads for later →](queues-and-scheduler.md)
