# Run SDL on a server

Run Swoopdl on a home server or a NAS (Docker, Unraid, any Linux machine) without
a window, and send it downloads from your phone or your browser: the server downloads them into
its own folders, such as a network share.

It is the same SDL as on a desktop: its list, categories, queues, Scheduler, speed limits and
torrents. You control it with the [remote control's page](remote-control.md) (from any phone or
computer on your network), the browser extension pointed at it, or its command line.

> **New:** the server mode is new in this version. Please
> [tell us how it goes](https://github.com/isubroto/swoopdl/issues).

## With Docker

Build the image from SDL's source (a published image comes later):

```sh
git clone https://github.com/isubroto/swoopdl
cd swoopdl
docker build -t swoopdl .
```

The first build is long (up to an hour on a small server: the whole program is optimised as
one). The image is small, about 175 MB: Debian's slim base, SDL's two programs and the
certificates downloads are checked against. It needs no desktop libraries: SDL loads those only
to open a window, which a server never does.

Then run it, with a folder for its settings and one for the downloads. Make both folders first,
as the user SDL will run as: a folder Docker makes for you belongs to `root`, and SDL can't use it.

```sh
mkdir -p /srv/sdl-config /srv/downloads
docker run -d --name sdl --restart unless-stopped \
  -p 8463:8463 \
  -v /srv/sdl-config:/config \
  -v /srv/downloads:/downloads \
  --user "$(id -u):$(id -g)" \
  swoopdl
```

- `/config` keeps the list, the settings, the certificate and the paired devices.
- `/downloads` is where files land: each category has its folder inside (`Music`, `Video`,
  `Torrents`…). Mount a network share there to download straight onto it.
- `--user`: the user that owns those folders (SDL runs as no particular user).

[docker/compose.yml](../docker/compose.yml) does the same with Docker Compose.

## Pair your phone

`docker logs sdl` shows the address to open and, while no device is paired, a pairing code with a
QR code:

```text
The remote control listens at: https://172.17.0.2:8463/
Its certificate's SHA-256 fingerprint: DE:26:7F:…
No device is paired yet. Open the address (or scan this) and enter the code 1037 1606 …
```

Inside a container, the address SDL finds is the container's own: give it the one you open, the
**server's** address with the port you published, as `-e SDL_REMOTE_URL=https://192.168.1.10:8463/`,
and the log and the QR code show that one. Then pair as
[Control SDL from your phone](remote-control.md#pair-your-phone) says. For another code, at any
time:

```sh
docker exec sdl swoopdl-cli pair
```

To open the page by the server's name (`https://nas.local:8463/`), give SDL that name:
`-e SDL_REMOTE_HOSTS=nas.local` (several: separated by commas). Other names are refused, so that
no web page can reach SDL through a name of its own.

## On Unraid

[docker/unraid.xml](../docker/unraid.xml) is a template: copy it to
`/boot/config/plugins/dockerMan/templates-user/` on the flash drive, then **Docker → Add
Container** and pick **swoopdl**. It maps `/config` to `appdata`, `/downloads` to a
share, the port 8463, and runs as `nobody:users` (99:100), as Unraid's shares expect. The image
must be built first (above), on the server or pushed to a registry you use. If the container's
log says a folder belongs to another user, give it to `nobody:users` once:
`chown -R 99:100 /mnt/user/appdata/swoopdl`.

## Without Docker

On any Linux machine with SDL installed (the `.deb`, `.rpm`, AppImage or `tar.gz`):

```sh
swoopdl --headless --data ~/sdl-server --downloads /srv/downloads
```

| Flag | Or the variable | What it sets |
|---|---|---|
| `--data <folder>` | `SDL_DATA_DIR` | the list, settings, certificate and paired devices |
| `--downloads <folder>` | `SDL_DOWNLOADS` | where downloads go (each category's folder inside) |
| `--port <number>` | `SDL_REMOTE_PORT` | the remote control's port (8463) |
| `--listen <address>` | `SDL_REMOTE_LISTEN` | where it listens: every local network address unless given |
| `--hosts <names>` | `SDL_REMOTE_HOSTS` | names besides its addresses the page may be opened by |
| | `SDL_REMOTE_URL` | the page's address as you open it, shown with the pairing code |

The remote control is on in this mode (`SDL_REMOTE=off` turns it off). It stops cleanly, saving
its list, when the system stops it (`docker stop`, systemd, Ctrl+C). It works on Windows and
macOS too, the same way.

The command line talks to it as to a desktop SDL, with the same data folder:
`SDL_DATA_DIR=~/sdl-server swoopdl-cli status` (once `api on`), `pair`, and adding
an address: `swoopdl /d https://example.com/file.zip`.

## Connect an aria2 client

Start `swoopdl --headless --aria2 on` or enable **Options → Remote control → aria2 RPC**. This listener works independently of the paired remote control. It is off by default.

Use `http://127.0.0.1:6800/jsonrpc` or `ws://127.0.0.1:6800/jsonrpc`. Copy the token in Options. Headless mode writes a generated secret to `aria2-secret` in the data directory. Set `SDL_ARIA2_SECRET` to supply your own secret of at least 16 characters without whitespace. In a JSON-RPC request, pass `token:<secret>` as the first parameter.

Clients can add downloads, inspect progress, pause, resume and remove items. Removing an item keeps its files. WebSocket clients can receive download events. Use `system.listMethods` to check supported calls.

| Flag | Environment variable | Purpose |
| --- | --- | --- |
| `--aria2 on` | `SDL_ARIA2` | Start the listener |
| `--aria2-port 6800` | `SDL_ARIA2_PORT` | Choose a TCP port |
| `--aria2-network on` | `SDL_ARIA2_NETWORK` | Also listen on selected LAN interfaces |
| `--aria2-pages on` | `SDL_ARIA2_PAGES` | Allow cross-origin web clients |

Keep the token private. Clients can control the download list. The listener uses plain HTTP and WebSocket. Keep LAN and web access off unless you trust the network and client.

## Send downloads from your browser

In the browser extension's menu, **Send downloads to → Another Swoopdl (a server)**: type the server's address,
open it once in that browser to accept its certificate, then enter a pairing code (`pair`
above). Downloads the extension catches, and **Download with Swoopdl** on a link,
then go to the server instead of this computer. The browser's cookies are not sent to the server:
a download that needs you to be signed in to a site stays with this computer.

## What a server doesn't do

- Video pages (yt-dlp) and image galleries need their helpers, which the image doesn't include.
- Nothing opens a window: a download that would ask a question (a duplicate, files already
  there) takes the choice set in the settings, or isn't added.
- Don't publish the port on the internet; reach your home network through a VPN instead.
